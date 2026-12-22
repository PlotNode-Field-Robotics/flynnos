use super::*;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A fresh temp directory, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> TempDir {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("disc-store-file-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn open(path: &Path) -> Result<FileStore, StoreError> {
    FileStore::open(path, SyncPolicy::Always, Recovery::Refuse)
}

fn open_truncating(path: &Path) -> Result<FileStore, StoreError> {
    FileStore::open(path, SyncPolicy::Manual, Recovery::TruncateTornTail)
}

/// Build a frame by hand, the way the format section says.
fn frame(records: &[&[u8]]) -> Vec<u8> {
    let mut body = Vec::new();
    for r in records {
        body.extend_from_slice(&(r.len() as u32).to_be_bytes());
        body.extend_from_slice(r);
    }
    let count = records.len() as u32;
    let body_len = body.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&count.to_be_bytes());
    out.extend_from_slice(&body_len.to_be_bytes());
    out.extend_from_slice(&frame_crc(count, body_len, &body).to_be_bytes());
    out.extend_from_slice(&body);
    out
}

/// Append `records`; returns the `seq` of the first one.
fn put(s: &mut impl Store<Error = StoreError>, records: &[&[u8]]) -> Result<u64, StoreError> {
    let first = s.len()?;
    let batch: Vec<Vec<u8>> = records.iter().map(|r| r.to_vec()).collect();
    s.append_batch(&batch)?;
    Ok(first)
}

fn read_all(s: &impl Store<Error = StoreError>) -> Vec<Vec<u8>> {
    (0..s.len().unwrap())
        .map(|i| s.read(i).unwrap().unwrap())
        .collect()
}

/// The same checks run against every store, as any later store will.
fn exercise(s: &mut impl Store<Error = StoreError>) {
    assert!(s.is_empty().unwrap());
    assert_eq!(s.len().unwrap(), 0);
    assert_eq!(s.read(0).unwrap(), None);
    assert_eq!(put(s, &[]), Err(StoreError::EmptyBatch));
    assert_eq!(put(s, &[b"one", b"", b"three"]), Ok(0));
    assert!(!s.is_empty().unwrap());
    assert_eq!(s.len().unwrap(), 3);
    assert_eq!(put(s, &[b"four"]), Ok(3));
    assert_eq!(s.len().unwrap(), 4);
    assert_eq!(s.read(0).unwrap(), Some(b"one".to_vec()));
    assert_eq!(s.read(1).unwrap(), Some(Vec::new()));
    assert_eq!(s.read(2).unwrap(), Some(b"three".to_vec()));
    assert_eq!(s.read(3).unwrap(), Some(b"four".to_vec()));
    assert_eq!(s.read(4).unwrap(), None);
    assert_eq!(s.read(u64::MAX).unwrap(), None);
    s.sync().unwrap();
}

#[test]
fn crc32_known_answers() {
    let mut c = Crc32::new();
    c.update(b"123456789");
    assert_eq!(c.finish(), 0xCBF4_3926);
    assert_eq!(Crc32::new().finish(), 0);
    let mut split = Crc32::new();
    split.update(b"1234");
    split.update(b"56789");
    assert_eq!(split.finish(), 0xCBF4_3926);
}

#[test]
fn frame_crc_covers_count_length_and_body() {
    let base = frame_crc(2, 10, b"0123456789");
    assert_eq!(frame_crc(2, 10, b"0123456789"), base);
    assert_ne!(frame_crc(3, 10, b"0123456789"), base);
    assert_ne!(frame_crc(2, 11, b"0123456789"), base);
    assert_ne!(frame_crc(2, 10, b"0123456780"), base);
}

#[test]
fn mem_store_behaves() {
    let mut s = MemStore::new();
    exercise(&mut s);
}

#[test]
fn file_store_behaves() {
    let dir = TempDir::new();
    let mut s = open(&dir.file("a.seg")).unwrap();
    exercise(&mut s);
}

#[test]
fn file_store_manual_sync_behaves() {
    let dir = TempDir::new();
    let mut s = open_truncating(&dir.file("a.seg")).unwrap();
    exercise(&mut s);
}

#[test]
fn new_file_is_just_the_magic() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let s = open(&p).unwrap();
    assert!(s.is_empty().unwrap());
    assert_eq!(fs::read(&p).unwrap(), b"DISCSEG1");
}

#[test]
fn on_disk_layout_is_exactly_the_documented_one() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = open(&p).unwrap();
    put(&mut s, &[b"ab", b""]).unwrap();
    let mut want = b"DISCSEG1".to_vec();
    want.extend_from_slice(&[0, 0, 0, 2]); // count
    want.extend_from_slice(&[0, 0, 0, 10]); // body_len
    want.extend_from_slice(&0x9af7_cfa3u32.to_be_bytes()); // crc (independent: zlib)
    want.extend_from_slice(&[0, 0, 0, 2, b'a', b'b', 0, 0, 0, 0]);
    assert_eq!(fs::read(&p).unwrap(), want);
    assert_eq!(frame(&[b"ab", b""]), want[8..]);
}

#[test]
fn reopen_reads_everything_back_and_appends_continue() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    {
        let mut s = open(&p).unwrap();
        put(&mut s, &[b"r0", b"r1"]).unwrap();
        put(&mut s, &[b"r2"]).unwrap();
    }
    let mut s = open(&p).unwrap();
    assert_eq!(s.len().unwrap(), 3);
    assert_eq!(
        read_all(&s),
        [b"r0".to_vec(), b"r1".to_vec(), b"r2".to_vec()]
    );
    assert_eq!(put(&mut s, &[b"r3", b"r4"]), Ok(3));
    drop(s);
    let s = open(&p).unwrap();
    assert_eq!(s.len().unwrap(), 5);
    assert_eq!(s.read(4).unwrap(), Some(b"r4".to_vec()));
}

#[test]
fn large_record_round_trips() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let big: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    let mut s = open(&p).unwrap();
    put(&mut s, &[b"x", &big]).unwrap();
    drop(s);
    let s = open(&p).unwrap();
    assert_eq!(s.read(1).unwrap(), Some(big));
}

#[test]
fn empty_batch_writes_nothing() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = open(&p).unwrap();
    assert_eq!(put(&mut s, &[]), Err(StoreError::EmptyBatch));
    assert_eq!(fs::read(&p).unwrap(), b"DISCSEG1");
}

/// FT-1506: a write cut short by a full disk leaves no torn tail behind, so
/// the reopen needs no room for a copy of it.
#[test]
fn a_full_disk_in_the_middle_of_a_frame_leaves_no_torn_tail() {
    let tmp = TempDir::new();
    let path = tmp.file("s.seg");
    let mut s = open(&path).unwrap();
    put(&mut s, &[b"first"]).unwrap();
    let good = fs::read(&path).unwrap();

    hook::full_disk_after(7);
    assert!(matches!(put(&mut s, &[b"second"]), Err(StoreError::Io(_))));
    assert_eq!(put(&mut s, &[b"third"]), Err(StoreError::Poisoned));
    drop(s);
    assert_eq!(fs::read(&path).unwrap(), good);
    assert_eq!(read_all(&open(&path).unwrap()), vec![b"first".to_vec()]);
}

/// FT-1506: a torn tail already there can be left in place and read around.
#[test]
fn reading_before_a_torn_tail_changes_nothing() {
    let tmp = TempDir::new();
    let path = tmp.file("s.seg");
    let mut s = open(&path).unwrap();
    put(&mut s, &[b"first"]).unwrap();
    drop(s);
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0]);
    fs::write(&path, &bytes).unwrap();

    let mut s = FileStore::open_read_only_before_torn_tail(&path).unwrap();
    assert_eq!(read_all(&s), vec![b"first".to_vec()]);
    assert_eq!(put(&mut s, &[b"x"]), Err(StoreError::Poisoned));
    drop(s);
    assert_eq!(fs::read(&path).unwrap(), bytes);

    // torn inside the header there is nothing to serve
    fs::write(&path, &MAGIC[..3]).unwrap();
    assert!(matches!(
        FileStore::open_read_only_before_torn_tail(&path),
        Err(StoreError::TornTail { .. })
    ));
}

#[test]
fn truncation_at_every_byte_of_the_last_frame_is_a_torn_tail() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = open(&p).unwrap();
    put(&mut s, &[b"first", b"second"]).unwrap();
    put(&mut s, &[b"third"]).unwrap();
    drop(s);
    let full = fs::read(&p).unwrap();
    let good_len = 8 + frame(&[b"first", b"second"]).len();
    assert_eq!(full.len(), good_len + frame(&[b"third"]).len());
    for cut in good_len + 1..full.len() {
        fs::write(&p, &full[..cut]).unwrap();
        assert_eq!(
            open(&p).unwrap_err(),
            StoreError::TornTail {
                valid_len: good_len as u64,
                file_len: cut as u64
            },
            "cut at {cut}"
        );
        assert_eq!(
            fs::read(&p).unwrap().len(),
            cut,
            "refusing leaves the file alone"
        );
    }
}

#[test]
fn truncate_recovery_cuts_to_the_last_whole_frame_and_appends_work() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = open(&p).unwrap();
    put(&mut s, &[b"first", b"second"]).unwrap();
    put(&mut s, &[b"third"]).unwrap();
    drop(s);
    let full = fs::read(&p).unwrap();
    let good_len = 8 + frame(&[b"first", b"second"]).len();
    for cut in [good_len, good_len + 1, good_len + 11, full.len() - 1] {
        fs::write(&p, &full[..cut]).unwrap();
        let mut s = open_truncating(&p).unwrap();
        assert_eq!(
            read_all(&s),
            [b"first".to_vec(), b"second".to_vec()],
            "cut {cut}"
        );
        assert_eq!(fs::read(&p).unwrap().len(), good_len);
        assert_eq!(put(&mut s, &[b"again"]), Ok(2));
        drop(s);
        let s = open(&p).unwrap();
        assert_eq!(s.len().unwrap(), 3);
        assert_eq!(s.read(2).unwrap(), Some(b"again".to_vec()));
    }
}

#[test]
fn a_whole_file_cut_inside_the_first_frame_keeps_only_the_magic() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = open(&p).unwrap();
    put(&mut s, &[b"only"]).unwrap();
    drop(s);
    let full = fs::read(&p).unwrap();
    fs::write(&p, &full[..full.len() - 2]).unwrap();
    assert_eq!(
        open(&p).unwrap_err(),
        StoreError::TornTail {
            valid_len: 8,
            file_len: full.len() as u64 - 2
        }
    );
    let s = open_truncating(&p).unwrap();
    assert!(s.is_empty().unwrap());
    assert_eq!(fs::read(&p).unwrap(), b"DISCSEG1");
}

#[test]
fn a_torn_magic_is_a_torn_tail_and_recovers_to_an_empty_store() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    for cut in 1..8usize {
        fs::write(&p, &b"DISCSEG1"[..cut]).unwrap();
        assert_eq!(
            open(&p).unwrap_err(),
            StoreError::TornTail {
                valid_len: 0,
                file_len: cut as u64
            }
        );
        let mut s = open_truncating(&p).unwrap();
        assert!(s.is_empty().unwrap());
        assert_eq!(fs::read(&p).unwrap(), b"DISCSEG1");
        assert_eq!(put(&mut s, &[b"x"]), Ok(0));
    }
}

#[test]
fn an_empty_file_is_made_into_a_store() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    fs::write(&p, b"").unwrap();
    let s = open(&p).unwrap();
    assert!(s.is_empty().unwrap());
    assert_eq!(fs::read(&p).unwrap(), b"DISCSEG1");
}

#[test]
fn wrong_magic_is_refused_even_when_short() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    fs::write(&p, b"NOTADISCFILE").unwrap();
    assert_eq!(open(&p).unwrap_err(), StoreError::BadMagic);
    assert_eq!(open_truncating(&p).unwrap_err(), StoreError::BadMagic);
    fs::write(&p, b"DX").unwrap();
    assert_eq!(open_truncating(&p).unwrap_err(), StoreError::BadMagic);
    assert_eq!(fs::read(&p).unwrap(), b"DX");
}

#[test]
fn a_flipped_byte_in_the_last_frame_is_a_torn_tail_never_read() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = open(&p).unwrap();
    put(&mut s, &[b"keep"]).unwrap();
    put(&mut s, &[b"damaged"]).unwrap();
    drop(s);
    let mut bytes = fs::read(&p).unwrap();
    let good_len = 8 + frame(&[b"keep"]).len();
    let last = bytes.len() - 1;
    bytes[last] ^= 0x01;
    fs::write(&p, &bytes).unwrap();
    assert_eq!(
        open(&p).unwrap_err(),
        StoreError::TornTail {
            valid_len: good_len as u64,
            file_len: bytes.len() as u64
        }
    );
    let s = open_truncating(&p).unwrap();
    assert_eq!(read_all(&s), [b"keep".to_vec()]);
}

#[test]
fn a_flipped_byte_before_the_end_is_corruption_and_never_repaired() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = open(&p).unwrap();
    put(&mut s, &[b"first"]).unwrap();
    put(&mut s, &[b"second"]).unwrap();
    drop(s);
    let mut bytes = fs::read(&p).unwrap();
    bytes[8 + 12 + 5] ^= 0x80; // inside the first frame's record
    fs::write(&p, &bytes).unwrap();
    let want = StoreError::Corrupt { offset: 8 };
    assert_eq!(open(&p).unwrap_err(), want);
    assert_eq!(open_truncating(&p).unwrap_err(), want);
    assert_eq!(fs::read(&p).unwrap(), bytes);
}

/// Four frames; returns the file's bytes and where each frame starts.
fn four_frames() -> (Vec<u8>, Vec<usize>) {
    let mut bytes = b"DISCSEG1".to_vec();
    let mut starts = Vec::new();
    for recs in [
        &[b"first".as_slice(), b"second"][..],
        &[b"third"],
        &[b"fourth", b""],
        &[b"fifth"],
    ] {
        starts.push(bytes.len());
        bytes.extend_from_slice(&frame(recs));
    }
    (bytes, starts)
}

/// Both ways of opening must name the damage at `offset` and change nothing.
fn assert_corrupt_and_untouched(p: &Path, bytes: &[u8], offset: usize, what: &str) {
    fs::write(p, bytes).unwrap();
    let want = StoreError::Corrupt {
        offset: offset as u64,
    };
    assert_eq!(open(p).unwrap_err(), want, "{what}");
    assert_eq!(open_truncating(p).unwrap_err(), want, "{what}");
    assert_eq!(fs::read(p).unwrap(), bytes, "{what}");
}

#[test]
fn a_damaged_length_before_the_end_is_corruption_and_never_cut() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let (good, starts) = four_frames();
    fs::write(&p, &good).unwrap();
    assert_eq!(open(&p).unwrap().len().unwrap(), 6);

    // Every frame but the last still has a whole frame after it.
    for &start in &starts[..3] {
        let mut bytes = good.clone();
        bytes[start + 4] = 0xff; // top byte of body_len
        assert_corrupt_and_untouched(&p, &bytes, start, "length past the end");

        // The damaged length may also end exactly at the end of the file.
        let mut bytes = good.clone();
        let to_end = (good.len() - start - 12) as u32;
        bytes[start + 4..start + 8].copy_from_slice(&to_end.to_be_bytes());
        assert_corrupt_and_untouched(&p, &bytes, start, "length to the end");
    }
}

#[test]
fn a_damaged_length_is_still_corruption_when_the_last_frame_is_torn() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let (mut bytes, starts) = four_frames();
    bytes[starts[1] + 4] = 0xff;
    // The third frame stays whole; the fourth is cut at every byte.
    for cut in starts[3]..bytes.len() {
        assert_corrupt_and_untouched(&p, &bytes[..cut], starts[1], &format!("cut at {cut}"));
    }
}

#[test]
fn a_torn_last_frame_after_several_is_still_cut() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let (good, starts) = four_frames();
    let last = starts[3];
    // Every cut: inside the header, right after it, and inside the body.
    for cut in last + 1..good.len() {
        fs::write(&p, &good[..cut]).unwrap();
        assert_eq!(
            open(&p).unwrap_err(),
            StoreError::TornTail {
                valid_len: last as u64,
                file_len: cut as u64
            },
            "cut at {cut}"
        );
        let s = open_truncating(&p).unwrap();
        assert_eq!(s.len().unwrap(), 5, "cut at {cut}");
        drop(s);
        assert_eq!(fs::read(&p).unwrap(), &good[..last], "cut at {cut}");
    }
}

#[test]
fn only_a_well_formed_frame_counts_as_a_whole_frame() {
    let good = frame(&[b"ab", b""]);
    assert!(starts_with_whole_frame(&good));
    let mut more = good.clone();
    more.push(7);
    assert!(starts_with_whole_frame(&more), "bytes after it are fine");
    for cut in 0..good.len() {
        assert!(!starts_with_whole_frame(&good[..cut]), "cut at {cut}");
    }
    for i in 0..good.len() {
        let mut bad = good.clone();
        bad[i] ^= 1;
        assert!(!starts_with_whole_frame(&bad), "flip at {i}");
    }
    // A right CRC does not save a wrong shape.
    let made = |count: u32, body: &[u8]| {
        let len = body.len() as u32;
        let mut f = count.to_be_bytes().to_vec();
        f.extend_from_slice(&len.to_be_bytes());
        f.extend_from_slice(&frame_crc(count, len, body).to_be_bytes());
        f.extend_from_slice(body);
        f
    };
    assert!(starts_with_whole_frame(&made(1, &[0, 0, 0, 1, 9])));
    assert!(!starts_with_whole_frame(&made(0, &[])));
    assert!(!starts_with_whole_frame(&made(1, &[0, 0, 0, 1, 9, 9])));
    assert!(!starts_with_whole_frame(&made(1, &[0, 0, 0, 2, 9])));
    assert!(!starts_with_whole_frame(&made(2, &[0, 0, 0, 1, 9])));
}

#[test]
fn a_huge_length_in_the_last_frame_header_is_torn_without_allocating() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut bytes = b"DISCSEG1".to_vec();
    bytes.extend_from_slice(&frame(&[b"ok"]));
    let good_len = bytes.len();
    bytes.extend_from_slice(&[0, 0, 0, 1, 0xff, 0xff, 0xff, 0xff, 0, 0, 0, 0, 1, 2, 3]);
    fs::write(&p, &bytes).unwrap();
    assert_eq!(
        open(&p).unwrap_err(),
        StoreError::TornTail {
            valid_len: good_len as u64,
            file_len: bytes.len() as u64
        }
    );
}

#[test]
fn a_short_partial_frame_header_is_torn() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut bytes = b"DISCSEG1".to_vec();
    bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 4, 9, 9, 9]); // 11 bytes: one short of a header
    fs::write(&p, &bytes).unwrap();
    assert_eq!(
        open(&p).unwrap_err(),
        StoreError::TornTail {
            valid_len: 8,
            file_len: 19
        }
    );
    bytes.push(9); // exactly 12 bytes: a whole header, but its body is missing
    fs::write(&p, &bytes).unwrap();
    assert_eq!(
        open(&p).unwrap_err(),
        StoreError::TornTail {
            valid_len: 8,
            file_len: 20
        }
    );
}

/// A frame with a valid CRC but a body that does not match its count.
fn framed(count: u32, body: &[u8]) -> Vec<u8> {
    let body_len = body.len() as u32;
    let mut out = Vec::new();
    out.extend_from_slice(&count.to_be_bytes());
    out.extend_from_slice(&body_len.to_be_bytes());
    out.extend_from_slice(&frame_crc(count, body_len, body).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn open_with_frame(f: &[u8]) -> Result<FileStore, StoreError> {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut bytes = b"DISCSEG1".to_vec();
    bytes.extend_from_slice(f);
    fs::write(&p, &bytes).unwrap();
    open(&p)
}

#[test]
fn well_checksummed_but_malformed_frames_are_corrupt() {
    let want = StoreError::Corrupt { offset: 8 };
    // count 0
    assert_eq!(open_with_frame(&framed(0, &[])).unwrap_err(), want);
    // count says 2, body holds 1
    assert_eq!(
        open_with_frame(&framed(2, &[0, 0, 0, 1, b'a'])).unwrap_err(),
        want
    );
    // count says 1, body holds 2 (trailing bytes)
    assert_eq!(
        open_with_frame(&framed(1, &[0, 0, 0, 1, b'a', 0, 0, 0, 0])).unwrap_err(),
        want
    );
    // record length runs past the body
    assert_eq!(
        open_with_frame(&framed(1, &[0, 0, 0, 9, b'a'])).unwrap_err(),
        want
    );
    // body too short for even a length
    assert_eq!(open_with_frame(&framed(1, &[0, 0])).unwrap_err(), want);
    // a record whose length ends exactly at the body end is fine
    let ok = open_with_frame(&framed(1, &[0, 0, 0, 1, b'a'])).unwrap();
    assert_eq!(read_all(&ok), [b"a".to_vec()]);
}

#[test]
fn poisoned_store_refuses_appends_and_reopen_recovers() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = open(&p).unwrap();
    put(&mut s, &[b"one"]).unwrap();
    s.poisoned = true;
    assert_eq!(put(&mut s, &[b"two"]), Err(StoreError::Poisoned));
    assert_eq!(s.len().unwrap(), 1);
    drop(s);
    let mut s = open(&p).unwrap();
    assert_eq!(put(&mut s, &[b"two"]), Ok(1));
}

#[test]
fn opening_in_a_missing_directory_is_an_io_error() {
    let dir = TempDir::new();
    let e = open(&dir.file("no-such-dir").join("a.seg")).unwrap_err();
    assert!(matches!(e, StoreError::Io(_)), "{e:?}");
}

#[test]
fn reads_do_not_disturb_appends() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = open(&p).unwrap();
    put(&mut s, &[b"one"]).unwrap();
    assert_eq!(s.read(0).unwrap(), Some(b"one".to_vec()));
    put(&mut s, &[b"two"]).unwrap();
    assert_eq!(s.read(0).unwrap(), Some(b"one".to_vec()));
    assert_eq!(s.read(1).unwrap(), Some(b"two".to_vec()));
    drop(s);
    assert_eq!(
        read_all(&open(&p).unwrap()),
        [b"one".to_vec(), b"two".to_vec()]
    );
}

#[test]
fn error_messages_name_the_problem() {
    let cases = [
        (StoreError::Io("boom".into()), "boom"),
        (StoreError::BadMagic, "magic"),
        (
            StoreError::TornTail {
                valid_len: 8,
                file_len: 20,
            },
            "torn tail: 8 bytes are whole frames, file is 20 bytes",
        ),
        (StoreError::Corrupt { offset: 77 }, "byte 77"),
        (StoreError::EmptyBatch, "at least one"),
        (StoreError::TooLarge, "too large"),
        (StoreError::Poisoned, "reopen"),
    ];
    for (e, needle) in cases {
        assert!(e.to_string().contains(needle), "{e} lacks {needle}");
    }
    let io: StoreError = io::Error::other("disk gone").into();
    assert_eq!(io, StoreError::Io("disk gone".into()));
}

// ---- fsync batching ----

fn batched(n: u32, ms: u64) -> SyncPolicy {
    SyncPolicy::Batched {
        max_batches: n,
        max_delay: Duration::from_millis(ms),
    }
}

#[test]
fn the_default_policy_is_always_and_nothing_is_pending() {
    assert_eq!(SyncPolicy::default(), SyncPolicy::Always);
    let dir = TempDir::new();
    let mut s = open(&dir.file("a.seg")).unwrap();
    assert_eq!(s.policy(), SyncPolicy::Always);
    put(&mut s, &[b"x"]).unwrap();
    assert_eq!(s.pending_batches(), 0);
}

#[test]
fn batched_syncs_every_n_batches() {
    let dir = TempDir::new();
    let mut s =
        FileStore::open(&dir.file("a.seg"), batched(3, 3_600_000), Recovery::Refuse).unwrap();
    let mut seen = Vec::new();
    for i in 0..7u8 {
        put(&mut s, &[&[i]]).unwrap();
        seen.push(s.pending_batches());
    }
    assert_eq!(seen, [1, 2, 0, 1, 2, 0, 1]);
    s.sync().unwrap();
    assert_eq!(s.pending_batches(), 0);
    assert_eq!(s.len().unwrap(), 7);
}

#[test]
fn batched_syncs_when_the_oldest_unsynced_batch_is_too_old() {
    let dir = TempDir::new();
    // delay 0: every write is already too old
    let mut s = FileStore::open(&dir.file("a.seg"), batched(1000, 0), Recovery::Refuse).unwrap();
    put(&mut s, &[b"a"]).unwrap();
    assert_eq!(s.pending_batches(), 0);
    // a real delay: first write stays pending, a later one after the delay syncs both
    s.set_policy(batched(1000, 40));
    put(&mut s, &[b"b"]).unwrap();
    assert_eq!(s.pending_batches(), 1);
    std::thread::sleep(Duration::from_millis(80));
    put(&mut s, &[b"c"]).unwrap();
    assert_eq!(s.pending_batches(), 0);
}

#[test]
fn batch_limit_zero_means_every_batch_and_manual_never_syncs_by_itself() {
    let dir = TempDir::new();
    let mut s =
        FileStore::open(&dir.file("a.seg"), batched(0, 3_600_000), Recovery::Refuse).unwrap();
    put(&mut s, &[b"a"]).unwrap();
    assert_eq!(s.pending_batches(), 0);
    s.set_policy(SyncPolicy::Manual);
    put(&mut s, &[b"b"]).unwrap();
    put(&mut s, &[b"c"]).unwrap();
    assert_eq!(s.pending_batches(), 2);
    // switching to Always syncs at the next write, pending included
    s.set_policy(SyncPolicy::Always);
    put(&mut s, &[b"d"]).unwrap();
    assert_eq!(s.pending_batches(), 0);
}

#[test]
fn batched_data_is_all_there_after_drop_and_reopen() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = FileStore::open(&p, batched(50, 3_600_000), Recovery::Refuse).unwrap();
    for i in 0..20u8 {
        put(&mut s, &[&[i], b"tail"]).unwrap();
    }
    assert_eq!(s.pending_batches(), 20);
    drop(s);
    let s = open(&p).unwrap();
    assert_eq!(s.len().unwrap(), 40);
    assert_eq!(read_all(&s)[38], vec![19]);
}

/// A power cut under `Batched` can leave any prefix of the file: every cut
/// inside the last frame is a torn tail that truncating recovery fixes, and
/// the store goes on appending afterwards.
#[test]
fn batched_store_recovers_from_a_cut_at_every_byte_of_the_tail() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = FileStore::open(&p, batched(10, 3_600_000), Recovery::Refuse).unwrap();
    put(&mut s, &[b"one", b"two"]).unwrap();
    put(&mut s, &[b"three"]).unwrap();
    put(&mut s, &[b"four", b"five"]).unwrap();
    drop(s);
    let full = fs::read(&p).unwrap();
    let keep = 8 + frame(&[b"one", b"two"]).len() + frame(&[b"three"]).len();
    for cut in keep..full.len() {
        fs::write(&p, &full[..cut]).unwrap();
        let mut s =
            FileStore::open(&p, batched(10, 3_600_000), Recovery::TruncateTornTail).unwrap();
        assert_eq!(s.len().unwrap(), 3, "cut at {cut}");
        assert_eq!(fs::metadata(&p).unwrap().len(), keep as u64);
        put(&mut s, &[b"after"]).unwrap();
        s.sync().unwrap();
        assert_eq!(read_all(&s)[3], b"after");
    }
}

/// A big ledger through the whole stack: DISC appends in place, the store
/// takes batched writes, a reopen replays everything and agrees.
#[test]
fn a_large_ledger_round_trips_through_a_batched_file_store() {
    use disc::{Ctx, Draft, State, append_in_place, load, persist_new_deferred};
    use disc_sha256::Sha256Digest as D;
    let ctx = |t| Ctx {
        t_src: t,
        tsrc: 1,
        ceiling: 1,
        rules: [0; 32],
        steps: 1,
        signer: 0,
    };
    let dir = TempDir::new();
    let p = dir.file("big.seg");
    let mut store = FileStore::open(&p, batched(64, 3_600_000), Recovery::Refuse).unwrap();
    let mut st = State::new();
    for i in 0..1500u64 {
        let d = Draft {
            kind: 1,
            sv: 1,
            stream: i % 7,
            sver: (i / 7) as u32 + 1,
            label: 1,
            credential: false,
            basis: None,
            payload: i.to_be_bytes().to_vec(),
        };
        append_in_place(&mut st, &[d], &ctx(i as i64), &D).unwrap();
        if i % 25 == 24 {
            persist_new_deferred(&mut store, &st).unwrap();
        }
    }
    persist_new_deferred(&mut store, &st).unwrap();
    assert!(
        store.pending_batches() > 0,
        "batched: not every write synced"
    );
    store.sync().unwrap();
    drop(store);
    let store = FileStore::open(&p, SyncPolicy::Always, Recovery::Refuse).unwrap();
    assert_eq!(store.len().unwrap(), 3000);
    let back = load(&store, &D).unwrap();
    assert_eq!(back, st);
    assert_eq!(back.stream_seqs(3).len(), 214);
}

#[test]
fn a_poisoned_store_refuses_sync_too() {
    let dir = TempDir::new();
    let mut s = open(&dir.file("a.seg")).unwrap();
    put(&mut s, &[b"one"]).unwrap();
    s.poisoned = true;
    assert_eq!(s.sync(), Err(StoreError::Poisoned));
}

#[test]
fn opening_an_existing_file_syncs_it() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let mut s = FileStore::open(&p, SyncPolicy::Manual, Recovery::Refuse).unwrap();
    put(&mut s, &[b"one"]).unwrap();
    assert_eq!(s.pending_batches(), 1);
    drop(s);
    let s = FileStore::open(&p, SyncPolicy::Manual, Recovery::Refuse).unwrap();
    assert_eq!(s.pending_batches(), 0);
    assert_eq!(s.len().unwrap(), 1);
}

#[test]
fn a_file_store_holding_another_history_is_refused_by_persist_new() {
    use disc::{Ctx, Draft, State, StoreFault, append_in_place, persist_new};
    use disc_sha256::Sha256Digest as D;
    let c = Ctx {
        t_src: 1,
        tsrc: 1,
        ceiling: 1,
        rules: [0; 32],
        steps: 1,
        signer: 0,
    };
    let mk = |payload: &[u8]| {
        let mut st = State::new();
        let d = Draft {
            kind: 1,
            sv: 1,
            stream: 1,
            sver: 1,
            label: 1,
            credential: false,
            basis: None,
            payload: payload.to_vec(),
        };
        append_in_place(&mut st, &[d], &c, &D).unwrap();
        st
    };
    let dir = TempDir::new();
    let mut store = open(&dir.file("a.seg")).unwrap();
    persist_new(&mut store, &mk(b"one")).unwrap();
    assert_eq!(
        persist_new(&mut store, &mk(b"two")),
        Err(StoreFault::Diverged)
    );
    assert_eq!(store.len().unwrap(), 2);
}

#[test]
fn policy_reports_the_policy_the_store_was_opened_or_set_with() {
    let dir = TempDir::new();
    let mut s = FileStore::open(&dir.file("a.seg"), batched(3, 50), Recovery::Refuse).unwrap();
    assert_eq!(s.policy(), batched(3, 50));
    s.set_policy(SyncPolicy::Manual);
    assert_eq!(s.policy(), SyncPolicy::Manual);
}

#[test]
fn sync_confirms_pending_batches() {
    let dir = TempDir::new();
    let mut s = FileStore::open(&dir.file("a.seg"), SyncPolicy::Manual, Recovery::Refuse).unwrap();
    put(&mut s, &[b"one"]).unwrap();
    put(&mut s, &[b"two"]).unwrap();
    assert_eq!(s.pending_batches(), 2);
    s.sync().unwrap();
    assert_eq!(s.pending_batches(), 0);
    assert!(s.pending_since.is_none());
}

#[test]
fn a_file_of_exactly_the_magic_is_an_empty_store_not_a_torn_tail() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    fs::write(&p, MAGIC).unwrap();
    let s = open(&p).unwrap();
    assert_eq!(s.len().unwrap(), 0);
    assert_eq!(fs::read(&p).unwrap(), MAGIC);
}

#[test]
fn parent_dir_is_the_parent_or_dot_for_a_bare_name() {
    assert_eq!(parent_dir(Path::new("a.seg")), Path::new("."));
    assert_eq!(parent_dir(Path::new("d/a.seg")), Path::new("d"));
    assert_eq!(parent_dir(Path::new("/x/y/a.seg")), Path::new("/x/y"));
    assert_eq!(parent_dir(Path::new("/a.seg")), Path::new("/"));
}

#[test]
fn creating_a_file_syncs_its_directory_and_opening_an_existing_one_does_not() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    let _ = hook::take();
    drop(open(&p).unwrap());
    assert_eq!(hook::take(), [hook::Event::SyncDir(dir.0.clone())]);
    // The file exists now: reopening it does not sync the directory again.
    drop(open(&p).unwrap());
    assert_eq!(hook::take(), []);
    // An existing but empty file gets its header written, still no dir sync.
    let q = dir.file("b.seg");
    fs::write(&q, b"").unwrap();
    drop(open(&q).unwrap());
    assert_eq!(hook::take(), []);
}

#[test]
fn sync_parent_syncs_the_directory_of_the_path() {
    let dir = TempDir::new();
    let _ = hook::take();
    sync_parent(&dir.file("x.seg")).unwrap();
    assert_eq!(hook::take(), [hook::Event::SyncDir(dir.0.clone())]);
    sync_parent(Path::new("bare.seg")).unwrap();
    assert_eq!(hook::take(), [hook::Event::SyncDir(PathBuf::from("."))]);
}

#[test]
fn drop_syncs_only_when_batches_are_pending_and_the_store_is_healthy() {
    let dir = TempDir::new();
    let manual = |name: &str| {
        FileStore::open(&dir.file(name), SyncPolicy::Manual, Recovery::Refuse).unwrap()
    };
    let drops = || {
        let mut v = hook::take();
        v.retain(|e| *e == hook::Event::DropSync);
        v
    };

    // Nothing written: nothing to sync.
    drop(manual("a.seg"));
    assert_eq!(drops(), []);

    // One pending batch: synced on drop.
    let mut s = manual("b.seg");
    put(&mut s, &[b"one"]).unwrap();
    drop(s);
    assert_eq!(drops(), [hook::Event::DropSync]);

    // Already synced: nothing pending.
    let mut s = manual("c.seg");
    put(&mut s, &[b"one"]).unwrap();
    s.sync().unwrap();
    drop(s);
    assert_eq!(drops(), []);

    // Pending but poisoned: left alone.
    let mut s = manual("d.seg");
    put(&mut s, &[b"one"]).unwrap();
    s.poisoned = true;
    drop(s);
    assert_eq!(drops(), []);
}

#[cfg(unix)]
#[test]
fn read_only_open_reads_a_0444_file_and_changes_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    {
        let mut s = open(&p).unwrap();
        put(&mut s, &[b"one", b"two"]).unwrap();
        put(&mut s, &[b"three"]).unwrap();
    }
    fs::set_permissions(&p, fs::Permissions::from_mode(0o444)).unwrap();
    let before = fs::read(&p).unwrap();
    let mtime = fs::metadata(&p).unwrap().modified().unwrap();
    let mut s = FileStore::open_read_only(&p).unwrap();
    assert_eq!(s.len().unwrap(), 3);
    assert_eq!(s.read(2).unwrap().unwrap(), b"three");
    // it never writes
    assert!(s.append_batch(&[b"x".to_vec()]).is_err());
    drop(s);
    assert_eq!(fs::read(&p).unwrap(), before);
    assert_eq!(fs::metadata(&p).unwrap().modified().unwrap(), mtime);
}

#[test]
fn read_only_open_refuses_missing_and_zero_length_and_creates_nothing() {
    let dir = TempDir::new();
    let missing = dir.file("none.seg");
    assert!(matches!(
        FileStore::open_read_only(&missing),
        Err(StoreError::Io(_))
    ));
    assert!(!missing.exists());
    let empty = dir.file("empty.seg");
    fs::write(&empty, b"").unwrap();
    assert!(matches!(
        FileStore::open_read_only(&empty),
        Err(StoreError::TornTail { .. })
    ));
    assert_eq!(fs::metadata(&empty).unwrap().len(), 0);
}

#[test]
fn read_only_open_leaves_a_torn_tail_alone() {
    let dir = TempDir::new();
    let p = dir.file("a.seg");
    {
        let mut s = open(&p).unwrap();
        put(&mut s, &[b"one"]).unwrap();
    }
    let mut bytes = fs::read(&p).unwrap();
    bytes.extend_from_slice(&[0, 0, 0, 1, 0, 0]);
    fs::write(&p, &bytes).unwrap();
    assert!(matches!(
        FileStore::open_read_only(&p),
        Err(StoreError::TornTail { .. })
    ));
    assert_eq!(fs::read(&p).unwrap(), bytes);
}
