//! A flipped byte in an exported ledger is never silent.
//!
//! Builds a ledger from the input with the real `append` and real SHA-256,
//! exports it, flips some bytes, and checks the claim in
//! `docs/proofs/chain-tamper.md`: the bytes no longer decode, or the decoded
//! records fail `verify_chain`, or the head moved. A tamper that leaves the
//! bytes unchanged (a byte flipped twice) is skipped.
#![no_main]

use arbitrary::Arbitrary;
use disc::{Ctx, Draft, State, append, decode_all, encode_all, verify_chain};
use disc_sha256::Sha256Digest;
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
struct Batch {
    t_src: i64,
    stream: u8,
    label: u8,
    payload: Vec<u8>,
}

#[derive(Arbitrary, Debug)]
struct Plan {
    batches: Vec<Batch>,
    // (byte position, non-zero xor mask)
    flips: Vec<(u16, u8)>,
}

fuzz_target!(|plan: Plan| {
    let d = Sha256Digest;
    let mut state = State::new();
    let mut versions = [0u32; 4];
    for b in plan.batches.iter().take(6) {
        let slot = usize::from(b.stream) % versions.len();
        let draft = Draft {
            kind: 1,
            sv: 1,
            stream: slot as u64,
            sver: versions[slot] + 1,
            label: b.label % 3,
            credential: false,
            basis: None,
            payload: b.payload.iter().copied().take(48).collect(),
        };
        let ctx = Ctx {
            t_src: b.t_src,
            tsrc: 1,
            ceiling: 2,
            rules: [0u8; 32],
            steps: 1,
            signer: 0,
        };
        if let Ok(s) = append(&state, &[draft], &ctx, &d) {
            state = s;
            versions[slot] += 1;
        }
    }
    let Some(head) = state.head() else { return };
    let good = encode_all(state.records()).expect("built records encode");
    let mut bytes = good.clone();
    for &(at, mask) in plan.flips.iter().take(4) {
        let i = usize::from(at) % bytes.len();
        bytes[i] ^= mask;
    }
    if bytes == good {
        return;
    }
    match decode_all(&bytes) {
        Err(_) => {}
        Ok(rs) => match verify_chain(&rs, &d) {
            Err(_) => {}
            Ok(h) => assert_ne!(h, Some(head), "a changed ledger verified with the same head"),
        },
    }
});
