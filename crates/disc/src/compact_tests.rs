//! FT-1913: the compact state against the plain list of records it was built
//! from. Every view of a record is recomputed from the list the slow, obvious
//! way and compared.

use crate::append::{append, append_in_place};
use crate::header::{FLAG_BASIS, FLAG_CLAMPED, FLAG_CREDENTIAL, Header, Record};
use crate::index::{SeqIndex, Seqs};
use crate::seal::{SEAL_KIND, SEAL_SV, Seal};
use crate::state::{State, encode_all, replay};
use crate::testutil::{Sha, ctx, draft, rechain};
use alloc::vec::Vec;

/// A record before `rechain` fills in `seq`, `plen`, `phash` and `prev`.
struct Odd {
    kind: u16,
    stream: u64,
    sver: u32,
    label: u8,
    flags: u8,
    basis: Option<[u8; 32]>,
    payload: Vec<u8>,
}

fn record(t: i64, epoch: u16, sv: u16, o: Odd) -> Record {
    let flags = o.flags | if o.basis.is_some() { FLAG_BASIS } else { 0 };
    Record {
        header: Header {
            seq: 0,
            epoch,
            t,
            kind: o.kind,
            sv,
            stream: o.stream,
            sver: o.sver,
            label: o.label,
            flags,
            plen: 0,
            phash: [0; 32],
            prev: [0; 32],
            basis: o.basis,
        },
        payload: o.payload,
    }
}

fn plain(kind: u16, stream: u64, sver: u32, payload: &[u8]) -> Odd {
    Odd {
        kind,
        stream,
        sver,
        label: 1,
        flags: 0,
        basis: None,
        payload: payload.to_vec(),
    }
}

/// Add one batch and its seal.
fn batch(rs: &mut Vec<Record>, t: i64, epoch: u16, clamp: u8, odds: Vec<Odd>) {
    let first = rs.len() as u64;
    let count = odds.len() as u16;
    for mut o in odds {
        o.flags |= clamp;
        rs.push(record(t, epoch, u16::MAX, o));
    }
    let seal = Seal {
        first,
        count,
        rules: [0xff; 32],
        steps: 255,
        tsrc: 4,
        signer: 255,
    };
    let mut o = plain(SEAL_KIND, 0, 0, &seal.encode());
    o.label = 0;
    o.flags = clamp;
    rs.push(record(t, epoch, SEAL_SV, o));
    rechain(rs);
}

/// Extreme times, kinds, streams and versions; empty, repeated and long
/// payloads; a basis that repeats, changes and comes back; every flag.
fn odd_history() -> Vec<Record> {
    let a = [0xaa; 32];
    let b = [0; 32];
    let with = |mut o: Odd, basis, label| {
        o.basis = Some(basis);
        o.label = label;
        o
    };
    let mut rs = Vec::new();
    batch(
        &mut rs,
        i64::MIN,
        1,
        0,
        alloc::vec![
            plain(1, u64::MAX, 1, b""),
            plain(u16::MAX, 0, 1, b"same"),
            with(plain(1, u64::MAX, 2, b"same"), a, 3),
            with(plain(1, 5, 1, &[7; 70_000]), a, 2),
        ],
    );
    let mut cred = plain(2, u64::MAX, 3, b"same");
    cred.flags = FLAG_CREDENTIAL;
    // `owner`, on the payload hash of a sealed record
    let sealed = rs[1].header.phash;
    batch(
        &mut rs,
        i64::MIN,
        1,
        FLAG_CLAMPED,
        alloc::vec![cred, with(plain(2, 5, 2, b"x"), b, 0)],
    );
    batch(
        &mut rs,
        -1,
        7,
        0,
        alloc::vec![
            with(plain(3, 6, 1, b""), a, 1),
            plain(3, 7, 1, b"y"),
            with(plain(3, 6, 2, b"z"), sealed, 4),
        ],
    );
    for i in 0..40u32 {
        batch(
            &mut rs,
            i64::MAX,
            u16::MAX,
            0,
            alloc::vec![
                plain(1, 9, i + 1, &i.to_le_bytes()),
                plain(9, 100 + u64::from(i), 1, b"same")
            ],
        );
    }
    rs
}

fn assert_same(st: &State, old: &[Record]) {
    assert_eq!(st.len(), old.len());
    assert_eq!(st.to_records(), old);
    assert_eq!(st.headers().len(), old.len());
    assert!(st.headers().rev().eq(old.iter().rev().map(|r| r.header)));
    assert_eq!(encode_all(&st.to_records()), encode_all(old));
    let seqs = |f: &dyn Fn(&Header) -> bool| -> Vec<u64> {
        old.iter()
            .filter(|r| f(&r.header))
            .map(|r| r.header.seq)
            .collect()
    };
    // the last record of a sealed history is a seal
    let first_sealed = |phash: [u8; 32]| {
        old.iter()
            .map(|r| r.header)
            .find(|h| h.kind != SEAL_KIND && h.phash == phash)
    };
    for r in old {
        let h = r.header;
        let chain = h.chain_hash(&Sha).unwrap();
        assert_eq!(st.header(h.seq), Some(h));
        assert_eq!(st.hash_of(h.seq), Some(&chain));
        assert_eq!(st.header_by_hash(&chain), Some(h));
        assert_eq!(st.payload(h.seq, &Sha).unwrap().as_ref(), r.payload);
        assert_eq!(st.seqs_of_kind(h.kind), seqs(&|x| x.kind == h.kind));
        if h.kind != SEAL_KIND {
            let stream = seqs(&|x| x.stream == h.stream && x.kind != SEAL_KIND);
            assert_eq!(st.stream_version(h.stream) as usize, stream.len());
            assert_eq!(st.stream_seqs(h.stream), stream);
        }
        assert_eq!(st.sealed_header(&h.phash), first_sealed(h.phash));
    }
    assert_eq!(st.header(old.len() as u64), None);
    assert_eq!(st.header_by_hash(&[0xee; 32]), None);
    assert_eq!(st.sealed_header(&[0xee; 32]), None);
    assert_eq!(st.head().map(|h| h.seq), old.last().map(|r| r.header.seq));
}

#[test]
fn regression_ft_1913_compact_state_gives_back_the_same_records() {
    let old = odd_history();
    let st = replay(&old, &Sha).unwrap();
    assert_same(&st, &old);
    // a run of one basis is held once, a basis that comes back again
    assert!(st.heap_bytes() > 0);
    // appending in place gives the same rows as replaying the result
    let mut next = st.clone();
    let mut d = draft(1, 9, 41, 3, b"more");
    d.basis = Some([0xaa; 32]);
    append_in_place(&mut next, &[d], &ctx(0), &Sha).unwrap();
    assert_same(&next, &next.to_records());
    assert_eq!(replay(&next.to_records(), &Sha).unwrap(), next);
}

#[test]
fn regression_ft_1913_every_cut_and_refused_batch_undoes_the_indexes() {
    let old = odd_history();
    let full = replay(&old, &Sha).unwrap();
    for (i, r) in old.iter().enumerate() {
        if r.header.kind != SEAL_KIND {
            continue;
        }
        let mut cut = full.clone();
        assert!(cut.truncate_to_batch(i + 1));
        assert_eq!(cut, replay(&old[..=i], &Sha).unwrap());
        assert_same(&cut, &old[..=i]);
    }
    let mut st = full.clone();
    let mut with_basis = draft(5, 1234, 1, 2, b"new");
    with_basis.basis = Some([3; 32]);
    let stale = draft(5, 9, 1, 1, b"stale");
    assert!(append_in_place(&mut st, &[with_basis, stale], &ctx(0), &Sha).is_err());
    assert_eq!(st, full);
    assert_same(&st, &old);
    let grown = append(&full, &[draft(5, 1234, 1, 1, b"new")], &ctx(0), &Sha).unwrap();
    assert_ne!(grown, full);
}

#[test]
fn stream_lists_stay_canonical() {
    let mut s = Seqs::default();
    assert_eq!(s.as_slice(), &[] as &[u64]);
    for n in 0..5 {
        s.push(n);
    }
    assert_eq!(s.as_slice(), &[0, 1, 2, 3, 4]);
    for _ in 0..4 {
        s.pop();
    }
    assert_eq!(s, Seqs::One(0));
    s.pop();
    assert_eq!(s, Seqs::default());
}

/// Keys that all share a home slot still resolve, and go in LIFO order.
#[test]
fn colliding_keys_probe_and_come_out_newest_first() {
    let keys: Vec<[u8; 32]> = (0..200u8)
        .map(|i| {
            let mut k = [0; 32];
            k[31] = i;
            k
        })
        .collect();
    let mut x = SeqIndex::default();
    for i in 0..keys.len() {
        x.insert(i as u64, |k| &keys[k]);
    }
    for gone in (0..keys.len()).rev() {
        assert_eq!(x.get(&keys[gone], |k| &keys[k]), Some(gone as u64));
        x.remove_newest(gone as u64, &keys[gone]);
        assert_eq!(x.get(&keys[gone], |k| &keys[k]), None);
        for i in 0..gone {
            assert_eq!(x.get(&keys[i], |k| &keys[k]), Some(i as u64));
        }
    }
    assert_eq!(x, SeqIndex::default());
}
