//! A flipped byte in an exported ledger is never silent.
//!
//! Builds a ledger from the input with the real `append` and real SHA-256,
//! exports it, flips some bytes, and checks the claim in
//! `docs/proofs/chain-tamper.md`: the bytes no longer decode, or the decoded
//! records fail `verify_chain`, or the head moved. Also whole-record tampers
//! (drop, reorder, splice in a copy, cut the tail). A tamper that leaves the
//! bytes unchanged is skipped. Positive control: cutting the tail at a batch
//! boundary leaves a valid ledger, which must verify with a different head.
#![no_main]

use arbitrary::Arbitrary;
use disc::{Ctx, Draft, Record, SEAL_KIND, State, append, decode_all, encode_all, verify_chain};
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
    // whole-record tampers: (kind, a, b)
    records: Vec<(u8, u8, u8)>,
}

/// Must not be silent: the records fail to encode, or the bytes do not decode,
/// or `verify_chain` fails, or the head moved.
fn assert_noticed(changed: &[Record], good: &[Record], head: disc::Head, what: &str) {
    let d = Sha256Digest;
    if changed == good {
        return;
    }
    let Ok(bytes) = encode_all(changed) else {
        return;
    };
    match decode_all(&bytes) {
        Err(_) => {}
        Ok(rs) => match verify_chain(&rs, &d) {
            Err(_) => {}
            Ok(h) => assert_ne!(h, Some(head), "{what}: a changed ledger kept its head"),
        },
    }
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
        let mask = if mask == 0 { 1 } else { mask };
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
            Ok(h) => assert_ne!(
                h,
                Some(head),
                "a changed ledger verified with the same head"
            ),
        },
    }

    // Whole-record tampers on the record list.
    let rs = state.records();
    let n = rs.len();
    for &(k, a, b) in plan.records.iter().take(4) {
        let (a, b) = (usize::from(a) % n, usize::from(b) % n);
        let mut v = rs.to_vec();
        match k % 4 {
            0 => {
                v.remove(a);
            }
            1 => v.swap(a, b),
            2 => v.insert(a, rs[b].clone()),
            _ => v[a] = rs[b].clone(),
        }
        assert_noticed(&v, rs, head, "record tamper");
    }

    // Positive control: a prefix that ends on a seal is a valid, shorter ledger
    // with a different head.
    for cut in 1..n {
        if rs[cut - 1].header.kind == SEAL_KIND {
            let p = &rs[..cut];
            let h = verify_chain(p, &d).expect("a prefix ending on a seal verifies");
            assert_ne!(h, Some(head), "a shorter ledger kept the head");
        }
    }
});
