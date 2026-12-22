//! The file store: opening damaged segment files and torn-tail recovery.
//!
//! The input is either the raw bytes of a segment file (when it starts with
//! the magic's first byte) or a plan for a file built with
//! the real store (batches of records) and then cut and bit-flipped. Opening
//! must never panic, `Refuse` must leave the file alone, and `TruncateTornTail`
//! must leave a file that opens cleanly with the same records. When the only
//! damage is a cut, recovery must keep exactly the whole batches before it.
#![no_main]

use arbitrary::{Arbitrary, Unstructured};
use disc::Store;
use disc_store_file::{FileStore, Recovery, StoreError, SyncPolicy};
use libfuzzer_sys::fuzz_target;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

const MAGIC: &[u8; 8] = b"DISCSEG1";

#[derive(Arbitrary, Debug)]
struct Built {
    batches: Vec<Vec<Vec<u8>>>,
    cut: Option<u16>,
    flips: Vec<(u16, u8)>,
}

/// One scratch file per fuzzing process (a fast, private place when there is one).
fn scratch() -> &'static PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| {
        let base = if cfg!(target_os = "linux") && PathBuf::from("/dev/shm").is_dir() {
            PathBuf::from("/dev/shm")
        } else {
            std::env::temp_dir()
        };
        base.join(format!("flynnos-fuzz-store-{}.seg", std::process::id()))
    })
}

/// Build a real segment file. Returns the bytes and, per whole batch, the file
/// length and the record count once that batch is written.
///
/// Every record byte gets its high bit set, so a cut frame can never contain a
/// whole valid one (open would then rightly say `Corrupt`, not `TornTail`, and
/// the cut-only promise below would not hold). A frame here is at most 284
/// bytes, so a header inside it needs a count under 0x100 and a small
/// `body_len`: both start with zero bytes. Record bytes are never zero, which
/// leaves only the real frame's own header and length fields to supply them.
/// Read from any of those offsets, the count is 0 or too big for the body, or
/// the next length comes out of record bytes and is over 2 GiB. The one shape
/// left is count 1, `body_len` 4 and an empty record, with the CRC taken from
/// record bytes; that CRC is 99 2e 74 ec, and 2e and 74 have no high bit.
fn build(b: &Built) -> (Vec<u8>, Vec<(usize, u64)>) {
    let path = scratch();
    let _ = fs::remove_file(path);
    let mut store = FileStore::open(path, SyncPolicy::Manual, Recovery::Refuse).expect("create");
    let mut marks = vec![(MAGIC.len(), 0u64)];
    for batch in b.batches.iter().take(6) {
        let recs: Vec<Vec<u8>> = batch
            .iter()
            .take(4)
            .map(|r| r.iter().take(64).map(|b| b | 0x80).collect())
            .collect();
        if recs.is_empty() {
            continue;
        }
        store.append_batch(&recs).expect("append");
        let len = fs::metadata(path).expect("stat").len() as usize;
        marks.push((len, store.len().expect("len")));
    }
    drop(store);
    (fs::read(path).expect("read"), marks)
}

fn read_all(s: &FileStore) -> Vec<Vec<u8>> {
    let n = s.len().expect("len");
    let v: Vec<Vec<u8>> = (0..n)
        .map(|i| s.read(i).expect("read").expect("present"))
        .collect();
    assert_eq!(s.read(n).expect("read past the end"), None);
    v
}

/// Open `bytes` both ways and check what recovery promises. Returns the
/// number of records recovered, or `None` if the file was refused outright.
fn check(bytes: &[u8]) -> Option<u64> {
    let path = scratch();
    fs::write(path, bytes).expect("write scratch");
    let refused = FileStore::open(path, SyncPolicy::Manual, Recovery::Refuse);
    if bytes.is_empty() {
        // An empty file is a new store: it gets its header.
        assert!(refused.is_ok());
        return Some(0);
    }
    // Refuse never touches the file.
    assert_eq!(fs::read(path).expect("read"), bytes);
    match refused {
        Ok(s) => {
            let n = s.len().expect("len");
            read_all(&s);
            drop(s);
            let t = FileStore::open(path, SyncPolicy::Manual, Recovery::TruncateTornTail)
                .expect("a clean file opens with truncation too");
            assert_eq!(t.len().expect("len"), n);
            assert_eq!(fs::read(path).expect("read"), bytes);
            Some(n)
        }
        Err(StoreError::TornTail {
            valid_len,
            file_len,
        }) => {
            assert_eq!(file_len, bytes.len() as u64);
            assert!(valid_len < file_len);
            let t = FileStore::open(path, SyncPolicy::Manual, Recovery::TruncateTornTail)
                .expect("a torn tail is cut");
            let n = t.len().expect("len");
            let kept = read_all(&t);
            drop(t);
            let after = fs::read(path).expect("read");
            if valid_len == 0 {
                assert_eq!(after, MAGIC);
            } else {
                assert_eq!(after, &bytes[..valid_len as usize]);
            }
            // After recovery the file opens without any help and holds the same records.
            let again = FileStore::open(path, SyncPolicy::Manual, Recovery::Refuse)
                .expect("a recovered file opens cleanly");
            assert_eq!(again.len().expect("len"), n);
            assert_eq!(read_all(&again), kept);
            Some(n)
        }
        Err(e) => {
            // Damage that is not a torn tail: truncation reports the same.
            let t = FileStore::open(path, SyncPolicy::Manual, Recovery::TruncateTornTail);
            assert_eq!(t.err(), Some(e));
            assert_eq!(fs::read(path).expect("read"), bytes);
            None
        }
    }
}

// The first byte picks the mode. A file starting with the magic's first byte
// ('D') is taken whole as the raw segment file, so seeds from `flynnos-junk`
// reach `check` intact. Anything else is read as a plan for a real store file.
fuzz_target!(|data: &[u8]| {
    if data.first() == Some(&MAGIC[0]) {
        check(data);
        return;
    }
    let Ok(b) = Built::arbitrary(&mut Unstructured::new(data)) else {
        return;
    };
    {
        let (mut bytes, marks) = build(&b);
        let flipped = !b.flips.is_empty();
        for &(at, bit) in b.flips.iter().take(4) {
            let i = usize::from(at) % bytes.len();
            bytes[i] ^= 1 << (bit % 8);
        }
        let mut cut_at = None;
        if let Some(c) = b.cut {
            let at = usize::from(c) % (bytes.len() + 1);
            bytes.truncate(at);
            cut_at = Some(at);
        }
        let got = check(&bytes);
        // Only a cut, no flips: recovery keeps exactly the whole batches.
        if !flipped {
            let at = cut_at.unwrap_or(bytes.len());
            let want = marks
                .iter()
                .filter(|(len, _)| *len <= at)
                .map(|&(_, n)| n)
                .max()
                .unwrap_or(0);
            let recovered = {
                let path = scratch();
                fs::write(path, &bytes).expect("write");
                let s = FileStore::open(path, SyncPolicy::Manual, Recovery::TruncateTornTail)
                    .expect("a cut file recovers");
                s.len().expect("len")
            };
            assert_eq!(recovered, want, "cut at {at} of {}", bytes.len());
            assert!(got.is_some());
        }
    }
});
