use super::*;
use disc::Store;
use disc::{decode_all, verify_chain};
use disc_store_file::{FileStore, Recovery, StoreError, SyncPolicy};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

fn tmp(tag: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    std::env::temp_dir().join(format!(
        "flynnos-junk-test-{}-{}-{tag}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

fn open_bytes(bytes: &[u8], recovery: Recovery) -> (Result<FileStore, StoreError>, PathBuf) {
    let p = tmp("seg");
    std::fs::write(&p, bytes).unwrap();
    (FileStore::open(&p, SyncPolicy::Manual, recovery), p)
}

#[test]
fn crc32_known_answer() {
    assert_eq!(crc32(&[b"123456789"]), 0xCBF4_3926);
    assert_eq!(crc32(&[b"1234", b"56789"]), 0xCBF4_3926);
}

#[test]
fn same_seed_same_bytes_and_unknown_kinds_are_none() {
    for k in LEDGER_KINDS {
        assert_eq!(
            ledger(k, &mut Rng::new(9)),
            ledger(k, &mut Rng::new(9)),
            "{k}"
        );
    }
    for k in STORE_KINDS {
        assert_eq!(
            store(k, &mut Rng::new(9)),
            store(k, &mut Rng::new(9)),
            "{k}"
        );
    }
    assert!(ledger("nope", &mut Rng::new(1)).is_none());
    assert!(store("nope", &mut Rng::new(1)).is_none());
}

#[test]
fn a_valid_ledger_export_verifies() {
    for seed in 0..30 {
        let b = ledger("valid", &mut Rng::new(seed)).unwrap();
        let recs = decode_all(&b).unwrap();
        assert!(verify_chain(&recs, &Sha256Digest).unwrap().is_some());
    }
    let b = ledger("empty", &mut Rng::new(1)).unwrap();
    assert_eq!(
        verify_chain(&decode_all(&b).unwrap(), &Sha256Digest),
        Ok(None)
    );
}

#[test]
fn damaged_ledger_exports_are_refused() {
    let must_fail = [
        "bit-flip",
        "trailing-junk",
        "bad-version",
        "reserved-flags",
        "bad-label",
        "epoch-zero",
        "basis-flag-mismatch",
        "plen-huge",
        "seal-lie",
        "time-backwards",
        "dropped",
        "duplicated",
    ];
    for k in must_fail {
        for seed in 0..60 {
            let b = ledger(k, &mut Rng::new(seed)).unwrap();
            let refused = match decode_all(&b) {
                Err(_) => true,
                Ok(recs) => verify_chain(&recs, &Sha256Digest).is_err(),
            };
            assert!(refused, "{k} seed {seed} was accepted");
        }
    }
    // The rest must at least never panic when read.
    for k in LEDGER_KINDS {
        for seed in 0..60 {
            let b = ledger(k, &mut Rng::new(seed)).unwrap();
            if let Ok(recs) = decode_all(&b) {
                let _ = verify_chain(&recs, &Sha256Digest);
            }
        }
    }
}

#[test]
fn valid_store_files_open_and_torn_ones_recover() {
    for seed in 0..40 {
        let b = store("valid", &mut Rng::new(seed)).unwrap();
        let (s, p) = open_bytes(&b, Recovery::Refuse);
        assert!(s.unwrap().len().unwrap() > 0);
        std::fs::remove_file(p).unwrap();

        for k in [
            "torn-short-magic",
            "torn-mid-header",
            "torn-mid-body",
            "torn-bad-crc-last",
        ] {
            let b = store(k, &mut Rng::new(seed)).unwrap();
            let (s, p) = open_bytes(&b, Recovery::Refuse);
            assert!(matches!(s, Err(StoreError::TornTail { .. })), "{k} {seed}");
            let (s, p2) = open_bytes(&b, Recovery::TruncateTornTail);
            let n = s.unwrap().len().unwrap();
            let again = FileStore::open(&p2, SyncPolicy::Manual, Recovery::Refuse).unwrap();
            assert_eq!(again.len().unwrap(), n, "{k} {seed}");
            std::fs::remove_file(p).unwrap();
            std::fs::remove_file(p2).unwrap();
        }
    }
}

#[test]
fn damaged_store_files_are_named_for_what_they_are() {
    for seed in 0..40 {
        for (k, want) in [
            ("corrupt-bad-crc-mid", "corrupt"),
            ("bad-magic", "magic"),
            ("count-zero", "corrupt"),
            ("inner-len-huge", "corrupt"),
            ("inner-len-overflow", "corrupt"),
            ("trailing-bytes-in-body", "corrupt"),
            ("count-too-big", "corrupt"),
            ("body-len-huge", "torn"),
        ] {
            let b = store(k, &mut Rng::new(seed)).unwrap();
            let (s, p) = open_bytes(&b, Recovery::Refuse);
            let got = match s {
                Err(StoreError::Corrupt { .. }) => "corrupt",
                Err(StoreError::BadMagic) => "magic",
                Err(StoreError::TornTail { .. }) => "torn",
                other => panic!("{k} seed {seed}: {other:?}"),
            };
            assert_eq!(got, want, "{k} seed {seed}");
            std::fs::remove_file(p).unwrap();
        }
    }
}

#[test]
fn zero_length_records_and_random_files_never_panic() {
    for seed in 0..40 {
        for k in ["zero-length-records", "random", "empty-file"] {
            let b = store(k, &mut Rng::new(seed)).unwrap();
            let (s, p) = open_bytes(&b, Recovery::TruncateTornTail);
            let _ = s;
            std::fs::remove_file(p).unwrap();
        }
    }
}
