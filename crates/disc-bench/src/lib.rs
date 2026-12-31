//! Workloads shared by the DISC benchmarks (`benches/disc.rs`). Synthetic data
//! only. This crate exists so that `disc` itself stays free of dependencies:
//! criterion lives here, and nothing depends on this crate.

#![forbid(unsafe_code)]

use disc::{Ctx, Draft, State, append_in_place};
use disc_sha256::Sha256Digest;

/// The context every bench batch uses.
pub fn ctx(t: i64) -> Ctx {
    Ctx {
        t_src: t,
        tsrc: 1,
        ceiling: 1,
        rules: [0; 32],
        steps: 1,
        signer: 0,
    }
}

/// Number of streams the workloads spread writes over.
pub const STREAMS: u64 = 64;

/// One synthetic draft per call: round-robin over `STREAMS`, `payload_len` bytes.
/// `i` is the draft's number in the whole ledger; it fixes stream and version.
pub fn draft(i: u64, payload_len: usize) -> Draft {
    Draft {
        kind: 1 + (i % 4) as u16,
        sv: 1,
        stream: i % STREAMS,
        sver: (i / STREAMS) as u32 + 1,
        label: 1,
        credential: false,
        basis: None,
        payload: vec![(i % 251) as u8; payload_len],
    }
}

/// A ledger of `batches` one-draft batches (so `2 * batches` records).
pub fn ledger(batches: u64, payload_len: usize) -> State {
    let mut st = State::new();
    for i in 0..batches {
        append_in_place(
            &mut st,
            &[draft(i, payload_len)],
            &ctx(i as i64),
            &Sha256Digest,
        )
        .expect("synthetic batch is valid");
    }
    st
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_workload_builds_a_valid_ledger() {
        let st = ledger(200, 32);
        assert_eq!(st.len(), 400);
        assert_eq!(st.stream_seqs(0).len(), 4);
        let again = disc::replay(&st.to_records(), &Sha256Digest).unwrap();
        assert_eq!(again, st);
    }
}
