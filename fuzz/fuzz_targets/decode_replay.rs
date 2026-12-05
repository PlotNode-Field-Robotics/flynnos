//! `decode_all` and `replay` on raw bytes.
//!
//! The bytes are a ledger export. Decoding must never panic; what decodes
//! must encode back to the same bytes; replay and `verify_chain` must agree
//! with each other and with the record list they were given. Hash chains are
//! out of reach for blind mutation, so the workflow seeds the corpus with the
//! `flynnos-junk` generator (valid and damaged histories).
#![no_main]

use disc::{decode_all, encode_all, replay, verify_chain};
use disc_sha256::Sha256Digest;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(records) = decode_all(data) else {
        return;
    };
    assert_eq!(encode_all(&records).expect("decoded records encode"), data);
    let d = Sha256Digest;
    match replay(&records, &d) {
        Ok(state) => {
            assert_eq!(state.records(), &records[..]);
            assert_eq!(verify_chain(&records, &d), Ok(state.head()));
            assert_eq!(state.head().is_none(), records.is_empty());
        }
        Err(e) => {
            assert_eq!(verify_chain(&records, &d), Err(e));
            // The error points at a record that exists, or one past the end
            // (a history that stops before its seal).
            assert!(e.seq <= records.len() as u64);
        }
    }
});
