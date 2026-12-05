//! `verify_chain` on histories built by the real `append`, then tampered.
//!
//! Structure-aware: the input is a plan of batches (drafts the kernel may
//! accept or refuse) and a list of tampers. A history that `append` built must
//! verify and survive an export/import round trip. A tamper that changes a
//! record must make verification fail (the chain is the whole point), except
//! cutting the tail at a batch boundary, which leaves a shorter valid chain.
#![no_main]

use arbitrary::Arbitrary;
use disc::{
    Ctx, Draft, Record, SEAL_KIND, State, append, decode_all, encode_all, replay, verify_chain,
};
use disc_sha256::Sha256Digest;
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
struct DraftSpec {
    kind: u16,
    sv: u16,
    stream: u8,
    stale: bool,
    label: u8,
    credential: bool,
    payload: Vec<u8>,
}

#[derive(Arbitrary, Debug)]
struct BatchSpec {
    t_src: i64,
    tsrc: u8,
    ceiling: u8,
    steps: u8,
    signer: u8,
    rules: [u8; 32],
    drafts: Vec<DraftSpec>,
}

#[derive(Arbitrary, Debug)]
enum Tamper {
    FlipBit { at: u16, bit: u8 },
    Drop { record: u8 },
    Swap { a: u8, b: u8 },
    Duplicate { record: u8 },
    CutTail { bytes: u16 },
}

#[derive(Arbitrary, Debug)]
struct Plan {
    batches: Vec<BatchSpec>,
    tampers: Vec<Tamper>,
}

fn build(plan: &Plan) -> State {
    let d = Sha256Digest;
    let mut state = State::new();
    let mut versions = [0u32; 4];
    for b in plan.batches.iter().take(8) {
        let mut drafts = Vec::new();
        let mut next = versions;
        for s in b.drafts.iter().take(6) {
            let slot = usize::from(s.stream) % next.len();
            next[slot] += 1;
            drafts.push(Draft {
                // Kind 0 is the seal's and is refused; keep most drafts acceptable
                // so the fuzzer spends its time on real histories.
                kind: s.kind.max(1),
                sv: s.sv,
                stream: slot as u64,
                sver: if s.stale { 0 } else { next[slot] },
                label: s.label % 3,
                credential: s.credential,
                basis: None,
                payload: s.payload.iter().copied().take(64).collect(),
            });
        }
        let ctx = Ctx {
            t_src: b.t_src,
            tsrc: b.tsrc % 5,
            ceiling: b.ceiling % 3,
            rules: b.rules,
            steps: b.steps,
            signer: b.signer,
        };
        // Refusals leave the state alone; the versions only advance on success.
        if let Ok(s) = append(&state, &drafts, &ctx, &d) {
            state = s;
            versions = next;
        }
    }
    state
}

fn tamper(records: &[Record], t: &Tamper) -> Option<Vec<Record>> {
    let mut v = records.to_vec();
    let n = v.len();
    match *t {
        Tamper::FlipBit { at, bit } => {
            let mut bytes = encode_all(records).ok()?;
            let i = usize::from(at) % bytes.len();
            bytes[i] ^= 1 << (bit % 8);
            // Bytes the format refuses are caught earlier than the chain.
            return decode_all(&bytes).ok();
        }
        Tamper::Drop { record } => {
            v.remove(usize::from(record) % n);
        }
        Tamper::Swap { a, b } => v.swap(usize::from(a) % n, usize::from(b) % n),
        Tamper::Duplicate { record } => {
            let i = usize::from(record) % n;
            v.insert(i, records[i].clone());
        }
        Tamper::CutTail { bytes } => {
            let mut b = encode_all(records).ok()?;
            b.truncate(b.len().saturating_sub(usize::from(bytes)));
            return decode_all(&b).ok();
        }
    }
    Some(v)
}

fuzz_target!(|plan: Plan| {
    let d = Sha256Digest;
    let state = build(&plan);
    let records = state.records().to_vec();

    // What the kernel built always verifies and round-trips.
    assert_eq!(verify_chain(&records, &d), Ok(state.head()));
    assert_eq!(replay(&records, &d), Ok(state.clone()));
    let bytes = encode_all(&records).expect("built records encode");
    assert_eq!(decode_all(&bytes).as_deref(), Ok(&records[..]));
    if records.is_empty() {
        return;
    }

    for t in plan.tampers.iter().take(4) {
        let Some(changed) = tamper(&records, t) else {
            continue;
        };
        let verdict = verify_chain(&changed, &d);
        if changed == records {
            assert_eq!(verdict, Ok(state.head()));
            continue;
        }
        if matches!(t, Tamper::CutTail { .. }) {
            // A cut that still decodes is a prefix of the history. It verifies
            // exactly when it ends at a batch end (a seal, or nothing at all).
            let n = changed.len();
            assert!(n <= records.len() && changed[..] == records[..n]);
            let at_batch_end = n == 0 || changed[n - 1].header.kind == SEAL_KIND;
            match verdict {
                Ok(head) => {
                    assert!(at_batch_end, "a cut in the middle of a batch verified");
                    let replayed = replay(&changed, &d).expect("verify_chain said Ok");
                    assert_eq!(replayed.head(), head);
                }
                Err(_) => assert!(!at_batch_end, "a prefix ending at a seal must verify"),
            }
            continue;
        }
        assert!(verdict.is_err(), "tamper {t:?} went unnoticed");
    }
});
