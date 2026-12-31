//! Kani proof harnesses for the DISC ledger.
//!
//! This file is not part of any Cargo package. `.github/workflows/nightly.yml`
//! copies it as `src/lib.rs` into a throwaway package that depends on the
//! `disc` crate by path, then runs `cargo kani` there. Under plain cargo the
//! file is an empty crate (everything is behind `cfg(kani)`), so nothing here
//! is shipped, tested or mutated by the workspace.
//!
//! The hash is replaced by `Lin`, a toy digest that is provably sensitive to
//! any single changed byte. SHA-256 is out of reach for a model checker. What
//! the harnesses prove is therefore the structure of DISC (what is hashed,
//! what is compared, what is refused), not the strength of a real hash:
//! collision resistance stays an assumption.
//!
//! Every harness is bounded: fixed-size buffers, one batch, one draft,
//! payloads of one or two bytes. The unwinding limits are set on each harness
//! and Kani's unwinding assertions stay on (they are on by default; never pass
//! a flag that turns them off).
//!
//! Harnesses (the nightly workflow runs them one by one):
//! - `header_roundtrip`: every header that encodes decodes back to itself
//!   and uses exactly the bytes it was encoded to; one that does not encode
//!   fails `check`.
//! - `header_decode_is_canonical`: whatever `decode` accepts, `encode`
//!   reproduces byte for byte (non-canonical bytes are refused).
//! - `header_refuses_short`, `header_refuses_version`,
//!   `header_refuses_reserved_flags`, `header_refuses_label`,
//!   `header_refuses_epoch_zero`: the named defect gives the named refusal.
//! - `seal_roundtrip`, `seal_refuses_wrong_length`: the 45-byte payload.
//!
//! Tamper lemmas (the structure behind "a changed ledger has a different head";
//! the written argument is `docs/proofs/chain-tamper.md`). They replace the
//! old whole-ledger harness `chain_tamper_detected` (unwind 170), which ran the
//! runner out of memory and is gone. No hash is involved in any of them:
//! - `record_decode_is_canonical`: whatever `Record::decode` accepts,
//!   `Record::encode` reproduces byte for byte.
//! - `different_headers_encode_differently`: two headers that both encode and
//!   are not equal give different bytes.
//! - `step_checks_sound`: when one replay step's checks pass, the record's
//!   `seq`, `prev`, `phash` and `plen` are exactly the expected values, time and
//!   epoch do not go back, and b2 is set only on a clamp.
//! - `step_refuses_seq`, `step_refuses_prev`, `step_refuses_phash`: the named
//!   defect gives the named refusal.
//!
//! State harnesses (compiled only with `--cfg kani_state`; NOT run):
//! - `append_from_empty`, `append_leaves_input_alone`,
//!   `replay_reproduces_append`: NOT RUN. They need `State`'s B-trees in
//!   symbolic execution, which Kani 0.68.0 could not finish in 25 minutes each
//!   (see the comment at the module). Their claims are NOT proven.
//!
//! Vacuity: every harness carries a `kani::cover!`, and the workflow fails the
//! job if any cover is UNSATISFIABLE, if any check is UNREACHABLE, or if the log
//! shows anything other than SUCCESS and SATISFIED. A proof whose assumptions
//! cannot be met, or whose Ok branch can never happen, would otherwise pass
//! without proving anything.

#[cfg(kani)]
mod proofs {
    use disc::{
        step_checks, Ctx, Digest, Draft, FormatError, Header, Record, Seal, VerifyKind, BASE_LEN,
        BASIS_LEN, FLAG_CLAMPED, SEAL_LEN,
    };

    /// A digest that changes whenever any one byte of the input changes. Each
    /// part is read in 32-byte blocks (the last block of a part is padded with
    /// zeros); the block is four little-endian 64-bit words, and word `w` of
    /// block `j` is multiplied by an odd number (invertible mod 2^64) and added
    /// into lane `w`. A single changed byte changes exactly one word, so it
    /// changes one lane by a non-zero amount. Blocks, not bytes: Kani's cost
    /// grows steeply with the unwind bound, so no loop here may run more than
    /// five times for the inputs of these harnesses (at most 152 payload
    /// bytes). Not collision resistant. Only for these proofs.
    struct Lin;

    impl Digest for Lin {
        fn digest(&self, parts: &[&[u8]]) -> [u8; 32] {
            let mut lanes = [0u64; 4];
            let mut j: u64 = 0;
            for part in parts {
                for chunk in part.chunks(32) {
                    let mut block = [0u8; 32];
                    block[..chunk.len()].copy_from_slice(chunk);
                    for w in 0..4usize {
                        let mut word = [0u8; 8];
                        word.copy_from_slice(&block[w * 8..w * 8 + 8]);
                        let weight = (((j << 2) | w as u64) << 1) | 1;
                        lanes[w] =
                            lanes[w].wrapping_add(u64::from_le_bytes(word).wrapping_mul(weight));
                    }
                    j += 1;
                }
            }
            let mut out = [0u8; 32];
            for (w, l) in lanes.iter().enumerate() {
                out[w * 8..w * 8 + 8].copy_from_slice(&l.to_le_bytes());
            }
            out
        }
    }

    fn ctx(t_src: i64) -> Ctx {
        Ctx {
            t_src,
            tsrc: 1,
            ceiling: 4,
            rules: [0u8; 32],
            steps: 1,
            signer: 0,
        }
    }

    fn draft(sver: u32, payload: &[u8]) -> Draft {
        Draft {
            kind: 1,
            sv: 1,
            stream: 7,
            sver,
            label: 1,
            credential: false,
            basis: None,
            payload: payload.to_vec(),
        }
    }

    fn any_header() -> Header {
        let has_basis: bool = kani::any();
        let basis: [u8; 32] = kani::any();
        Header {
            seq: kani::any(),
            epoch: kani::any(),
            t: kani::any(),
            kind: kani::any(),
            sv: kani::any(),
            stream: kani::any(),
            sver: kani::any(),
            label: kani::any(),
            flags: kani::any(),
            plen: kani::any(),
            phash: kani::any(),
            prev: kani::any(),
            basis: if has_basis { Some(basis) } else { None },
        }
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn header_roundtrip() {
        let h = any_header();
        match h.encode() {
            Ok(bytes) => {
                kani::cover!(h.basis.is_some(), "an encodable header with a basis");
                kani::cover!(h.basis.is_none(), "an encodable header without a basis");
                let want = if h.basis.is_some() {
                    BASE_LEN + BASIS_LEN
                } else {
                    BASE_LEN
                };
                assert!(bytes.len() == want);
                let (g, used) = Header::decode(&bytes).expect("canonical bytes decode");
                assert!(g == h);
                assert!(used == bytes.len());
            }
            Err(_) => {
                kani::cover!(true, "a header that does not encode");
                assert!(h.check().is_err());
            }
        }
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn header_decode_is_canonical() {
        let buf: [u8; 137] = kani::any();
        let n: usize = kani::any();
        kani::assume(n <= 137);
        if let Ok((h, used)) = Header::decode(&buf[..n]) {
            kani::cover!(h.basis.is_some(), "an accepted header with a basis");
            kani::cover!(h.basis.is_none(), "an accepted header without a basis");
            assert!(used <= n);
            let again = h.encode().expect("an accepted header re-encodes");
            assert!(again.len() == used);
            assert!(again[..] == buf[..used]);
        }
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn record_decode_is_canonical() {
        let buf: [u8; 139] = kani::any();
        let n: usize = kani::any();
        kani::assume(n <= 139);
        if let Ok((r, used)) = Record::decode(&buf[..n]) {
            kani::cover!(r.header.basis.is_none(), "an accepted record without a basis");
            kani::cover!(!r.payload.is_empty(), "an accepted record with a payload");
            assert!(used <= n);
            let again = r.encode().expect("an accepted record re-encodes");
            assert!(again.len() == used);
            assert!(again[..] == buf[..used]);
        }
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn different_headers_encode_differently() {
        let a = any_header();
        let b = any_header();
        kani::assume(a != b);
        if let (Ok(x), Ok(y)) = (a.encode(), b.encode()) {
            kani::cover!(true, "two different headers that both encode");
            assert!(x != y);
        }
    }

    fn any_step() -> (Header, usize, [u8; 32], u64, [u8; 32], Option<i64>, u16) {
        let has_t: bool = kani::any();
        let t: i64 = kani::any();
        (
            any_header(),
            kani::any(),
            kani::any(),
            kani::any(),
            kani::any(),
            if has_t { Some(t) } else { None },
            kani::any(),
        )
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn step_checks_sound() {
        let (hd, plen, ph, seq, prev, t_prev, epoch) = any_step();
        if step_checks(&hd, plen, &ph, seq, &prev, t_prev, epoch).is_ok() {
            kani::cover!(t_prev.is_some(), "a step that passes with a previous time");
            kani::cover!(hd.flags & FLAG_CLAMPED != 0, "a step that passes on a clamp");
            assert!(hd.check().is_ok());
            assert!(usize::try_from(hd.plen) == Ok(plen));
            assert!(hd.seq == seq);
            assert!(hd.prev == prev);
            assert!(hd.phash == ph);
            if let Some(p) = t_prev {
                assert!(hd.t >= p);
            }
            if hd.flags & FLAG_CLAMPED != 0 {
                assert!(t_prev == Some(hd.t));
            }
            assert!(hd.epoch >= epoch);
        }
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn step_refuses_seq() {
        let (hd, plen, ph, seq, prev, t_prev, epoch) = any_step();
        kani::assume(hd.check().is_ok() && usize::try_from(hd.plen) == Ok(plen));
        kani::assume(hd.seq != seq);
        kani::cover!(true, "the assumptions can be met");
        assert!(step_checks(&hd, plen, &ph, seq, &prev, t_prev, epoch) == Err(VerifyKind::Seq));
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn step_refuses_prev() {
        let (hd, plen, ph, seq, prev, t_prev, epoch) = any_step();
        kani::assume(hd.check().is_ok() && usize::try_from(hd.plen) == Ok(plen));
        kani::assume(hd.seq == seq && hd.prev != prev);
        kani::cover!(true, "the assumptions can be met");
        assert!(step_checks(&hd, plen, &ph, seq, &prev, t_prev, epoch) == Err(VerifyKind::Prev));
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn step_refuses_phash() {
        let (hd, plen, ph, seq, prev, t_prev, epoch) = any_step();
        kani::assume(hd.check().is_ok() && usize::try_from(hd.plen) == Ok(plen));
        kani::assume(hd.seq == seq && hd.prev == prev && hd.phash != ph);
        kani::cover!(true, "the assumptions can be met");
        assert!(step_checks(&hd, plen, &ph, seq, &prev, t_prev, epoch) == Err(VerifyKind::Phash));
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn header_refuses_short() {
        let buf: [u8; 137] = kani::any();
        let n: usize = kani::any();
        kani::assume(n < BASE_LEN);
        kani::cover!(true, "the assumptions can be met");
        assert!(Header::decode(&buf[..n]) == Err(FormatError::Short));
        // A basis flag with only the base bytes present is also short.
        let mut b = buf;
        b[0] = 1;
        b[36] |= 1;
        let m: usize = kani::any();
        kani::assume(m >= BASE_LEN && m < BASE_LEN + BASIS_LEN);
        assert!(Header::decode(&b[..m]) == Err(FormatError::Short));
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn header_refuses_version() {
        let buf: [u8; 137] = kani::any();
        kani::assume(buf[0] != 1);
        kani::cover!(true, "the assumptions can be met");
        assert!(Header::decode(&buf) == Err(FormatError::Version));
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn header_refuses_reserved_flags() {
        let buf: [u8; 137] = kani::any();
        kani::assume(buf[0] == 1);
        kani::assume(buf[36] & 0xF8 != 0);
        kani::cover!(true, "the assumptions can be met");
        assert!(Header::decode(&buf) == Err(FormatError::ReservedFlags));
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn header_refuses_label() {
        let buf: [u8; 137] = kani::any();
        kani::assume(buf[0] == 1);
        kani::assume(buf[36] & 0xF8 == 0);
        kani::assume(buf[35] > 4);
        kani::cover!(true, "the assumptions can be met");
        assert!(Header::decode(&buf) == Err(FormatError::Label));
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(140)]
    fn header_refuses_epoch_zero() {
        let buf: [u8; 137] = kani::any();
        kani::assume(buf[0] == 1);
        kani::assume(buf[36] & 0xF8 == 0);
        kani::assume(buf[35] <= 4);
        kani::assume(buf[9] == 0 && buf[10] == 0);
        // A document or owner label needs a basis (refused first); skip it.
        kani::assume(buf[35] < 3 || buf[36] & 1 == 1);
        kani::cover!(true, "the assumptions can be met");
        assert!(Header::decode(&buf) == Err(FormatError::Epoch));
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    fn seal_roundtrip() {
        let s = Seal {
            first: kani::any(),
            count: kani::any(),
            rules: kani::any(),
            steps: kani::any(),
            tsrc: kani::any(),
            signer: kani::any(),
        };
        let bytes = s.encode();
        if s.tsrc <= 4 {
            kani::cover!(true, "a seal with a valid time source");
            assert!(Seal::decode(&bytes) == Ok(s));
        } else {
            kani::cover!(true, "a seal with an invalid time source");
            assert!(Seal::decode(&bytes) == Err(FormatError::SealPayload));
        }
    }

    #[kani::proof]
    #[kani::solver(kissat)]
    #[kani::unwind(60)]
    fn seal_refuses_wrong_length() {
        let buf: [u8; 48] = kani::any();
        let n: usize = kani::any();
        kani::assume(n <= 48 && n != SEAL_LEN);
        kani::cover!(true, "the assumptions can be met");
        assert!(Seal::decode(&buf[..n]) == Err(FormatError::SealPayload));
    }

    // The harnesses below need `State`, which keeps its stream versions and
    // sealed payload hashes in `BTreeMap` / `BTreeSet`. They sit in a module
    // that is compiled only with `--cfg kani_state`, and carry the proof
    // attribute only behind `cfg_attr`, so the workflow's plain-attribute
    // search does not find them. None of them is run, and nothing builds them
    // either (no CI step compiles this module: it needs the Kani compiler). Reason (GitHub runs, Kani
    // 0.68.0, 2026-12-05): with the 32-byte `memcmp` floor on the unwind bound
    // (33), a single `append` from the empty ledger with a concrete draft
    // already runs past 25 minutes in symbolic execution, because Kani unrolls
    // the std B-tree search loops to the bound; at unwind 14 the same call
    // takes 2 seconds. They become runnable if `State` stops using B-trees (a
    // sorted `Vec` would do) or if Kani's cost on them drops. Until then the
    // claims they state below are NOT proven.
    #[cfg(kani_state)]
    mod state_proofs {
        use super::{ctx, draft, Lin};
        use disc::{
            append, decode_all, encode_all, replay, verify_chain, Ctx, Draft, Seal, State,
            FLAG_CLAMPED,
        };

        #[cfg_attr(kani, kani::proof)]
        #[kani::unwind(34)]
        fn append_leaves_input_alone() {
            let base = append(&State::new(), &[draft(1, b"hi")], &ctx(1000), &Lin).expect("append");
            let before = base.clone();
            let basis_present: bool = kani::any();
            let basis: [u8; 32] = kani::any();
            let d = Draft {
                kind: kani::any(),
                sv: kani::any(),
                stream: kani::any(),
                sver: kani::any(),
                label: kani::any(),
                credential: kani::any(),
                basis: if basis_present { Some(basis) } else { None },
                payload: [kani::any::<u8>()].to_vec(),
            };
            let c = Ctx {
                t_src: kani::any(),
                tsrc: kani::any(),
                ceiling: kani::any(),
                rules: kani::any(),
                steps: kani::any(),
                signer: kani::any(),
            };
            if let Ok(new) = append(&base, core::slice::from_ref(&d), &c, &Lin) {
                kani::cover!(c.t_src < 1000, "an accepted draft whose time is clamped");
                kani::cover!(
                    c.t_src >= 1000,
                    "an accepted draft whose time is not clamped"
                );
                kani::cover!(
                    d.label > c.ceiling,
                    "an accepted draft whose label is lowered"
                );
                kani::cover!(d.basis.is_some(), "an accepted draft with a basis");
                let (old, now) = (before.to_records(), new.to_records());
                assert!(now.len() == old.len() + 2);
                assert!(now[..old.len()] == old[..]);
                for (k, r) in now.iter().enumerate() {
                    assert!(r.header.seq == k as u64);
                }
                // The draft is record 2, its seal record 3; the previous time is 1000.
                let clamped = c.t_src < 1000;
                let t = if clamped { 1000 } else { c.t_src };
                assert!(now[2].header.t == t && now[3].header.t == t);
                assert!((now[2].header.flags & FLAG_CLAMPED != 0) == clamped);
                assert!(now[2].header.label == d.label.min(c.ceiling));
                assert!(now[2].header.label <= c.ceiling);
                assert!(now[2].header.prev == now[1].header.chain_hash(&Lin).expect("hash"));
            }
            // Tripwire only: `append` takes `&State`, so the borrow checker already
            // guarantees this. It proves nothing about `append`'s logic.
            assert!(base == before);
        }

        // k = 1..=4 batches (up to 8 records), each with a symbolic time and a
        // symbolic one-byte payload, on one stream (sver counts up).
        #[cfg_attr(kani, kani::proof)]
        #[kani::unwind(34)]
        fn replay_reproduces_append() {
            let k: u32 = kani::any();
            kani::assume(k >= 1 && k <= 4);
            let mut s = State::new();
            let mut j = 0u32;
            while j < k {
                let c = ctx(kani::any());
                s = append(&s, &[draft(j + 1, &[kani::any::<u8>()])], &c, &Lin).expect("append");
                j += 1;
            }
            kani::cover!(k == 4, "four batches");
            assert!(replay(&s.to_records(), &Lin) == Ok(s.clone()));
            assert!(verify_chain(&s.to_records(), &Lin) == Ok(s.head()));
            let bytes = encode_all(&s.to_records()).expect("encode");
            let back = decode_all(&bytes).expect("decode");
            assert!(back[..] == s.to_records()[..]);
            assert!(replay(&back, &Lin) == Ok(s));
        }

        #[cfg_attr(kani, kani::proof)]
        #[kani::unwind(12)]
        fn append_from_empty() {
            let d = Draft {
                kind: kani::any(),
                sv: kani::any(),
                stream: 7,
                sver: kani::any(),
                label: kani::any(),
                credential: kani::any(),
                basis: None,
                payload: [kani::any::<u8>()].to_vec(),
            };
            let c = Ctx {
                t_src: kani::any(),
                tsrc: kani::any(),
                ceiling: kani::any(),
                rules: [0u8; 32],
                steps: kani::any(),
                signer: kani::any(),
            };
            if let Ok(s) = append(&State::new(), core::slice::from_ref(&d), &c, &Lin) {
                kani::cover!(
                    d.label > c.ceiling,
                    "an accepted draft whose label is lowered"
                );
                let rs = s.to_records();
                assert!(rs.len() == 2);
                assert!(rs[0].header.seq == 0 && rs[1].header.seq == 1);
                assert!(rs[0].header.t == c.t_src && rs[1].header.t == c.t_src);
                assert!(rs[0].header.flags & FLAG_CLAMPED == 0);
                assert!(rs[0].header.label == d.label.min(c.ceiling));
                assert!(rs[1].header.kind == 0);
                let seal = Seal::decode(&rs[1].payload).expect("the seal decodes");
                assert!(seal.first == 0 && seal.count == 1);
                assert!(seal.tsrc == c.tsrc && seal.steps == c.steps && seal.signer == c.signer);
            } else {
                kani::cover!(true, "a refused draft");
            }
        }
    }
}
