//! FT-1913: payloads released from a state and read back from the segment.

use super::*;
use disc::{
    Ctx, Draft, PayloadFault, State, append_in_place, load, load_released, persist_new,
    persist_new_deferred, replay,
};
use disc_sha256::Sha256Digest as D;
use std::fs;
use std::path::PathBuf;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("disc-payload-{}-{name}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        Dir(d)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn body(n: u64) -> Vec<u8> {
    // lengths 0..600, different content for every record
    let mut p = format!("record {n} ").into_bytes();
    p.resize((n * 37 % 600) as usize, n as u8);
    p
}

/// One batch of `n` records, numbered from `from`.
fn batch(st: &mut State, from: u64, n: u64) {
    let drafts: Vec<Draft> = (from..from + n)
        .map(|i| Draft {
            kind: 1,
            sv: 1,
            stream: 1000 + i,
            sver: 1,
            label: 1,
            credential: false,
            basis: None,
            payload: body(i),
        })
        .collect();
    let ctx = Ctx {
        t_src: 1000 + from as i64,
        tsrc: 1,
        ceiling: 2,
        rules: [0; 32],
        steps: n as u8,
        signer: 0,
    };
    append_in_place(st, &drafts, &ctx, &D).unwrap();
}

/// Three batches written to `path`; the store, and the state with every payload.
fn ledger(path: &Path) -> (FileStore, State) {
    let mut s = FileStore::open(path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    let mut st = State::new();
    for b in 0..3 {
        batch(&mut st, b * 20, 20);
        persist_new(&mut s, &st).unwrap();
    }
    (s, st)
}

fn released(s: &FileStore, whole: &State) -> State {
    let mut st = whole.clone();
    st.release_payloads(s.payload_source().unwrap());
    st
}

fn assert_reads_back(st: &State, whole: &State) {
    assert_eq!(st.len(), whole.len());
    for r in &whole.to_records() {
        let seq = r.header.seq;
        assert_eq!(st.payload(seq, &D).unwrap().as_ref(), r.payload, "{seq}");
    }
}

#[test]
fn regression_ft_1913_every_payload_reads_back_equal() {
    let dir = Dir::new("equal");
    let path = dir.0.join("a.seg");
    let (s, whole) = ledger(&path);
    let st = released(&s, &whole);
    let held = |st: &State| st.held_payload_bytes() as usize;
    // only the newest record (the last seal) keeps its payload
    assert_eq!(held(&st), whole.to_records().last().unwrap().payload.len());
    assert_reads_back(&st, &whole);
    assert_eq!(st.head(), whole.head());
    // released records refuse to be written or replayed, not written wrong
    assert!(st.to_records()[1].encode().is_err());
    assert!(replay(&st.to_records(), &D).is_err());
    let e = st.payload(whole.len() as u64, &D).unwrap_err();
    assert_eq!(e.kind, PayloadFault::Missing);
    // a restart sees the same history
    drop(s);
    let s = FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    assert_eq!(load(&s, &D).unwrap(), whole);
    let lean = load_released(&s, &D).unwrap();
    assert_eq!(held(&lean), held(&st));
    assert_eq!(lean.head(), whole.head());
    assert_reads_back(&lean, &whole);
    assert_reads_back(&released(&s, &whole), &whole);
}

#[test]
fn regression_ft_1913_nothing_is_released_before_it_is_synced() {
    let dir = Dir::new("sync");
    let mut s =
        FileStore::open(&dir.0.join("a.seg"), SyncPolicy::Manual, Recovery::Refuse).unwrap();
    let mut st = State::new();
    batch(&mut st, 0, 5);
    persist_new_deferred(&mut s, &st).unwrap();
    let src = s.payload_source().unwrap();
    assert_eq!(src.durable_len(), 0);
    st.release_payloads(src.clone());
    assert!(
        st.to_records()
            .iter()
            .all(|r| r.payload.len() == r.header.plen as usize)
    );
    s.sync().unwrap();
    st.release_payloads(src);
    assert!(st.to_records()[0].payload.is_empty() && st.to_records()[1].payload.is_empty());
    assert_eq!(st.payload(1, &D).unwrap().as_ref(), body(1));
    // the store still takes the next batch
    batch(&mut st, 5, 5);
    persist_new(&mut s, &st).unwrap();
}

#[test]
fn regression_ft_1913_a_cut_or_changed_file_is_an_error_not_data() {
    let dir = Dir::new("bad");
    let path = dir.0.join("a.seg");
    let (s, whole) = ledger(&path);
    let st = released(&s, &whole);
    let good = fs::read(&path).unwrap();
    // one flipped payload byte: that record only
    let want = body(7);
    let at = good.windows(want.len()).position(|w| w == want).unwrap();
    let mut bad = good.clone();
    bad[at + 3] ^= 1;
    fs::write(&path, &bad).unwrap();
    let e = st.payload(7, &D).unwrap_err();
    assert_eq!((e.seq, e.kind), (7, PayloadFault::Mismatch));
    assert!(e.to_string().contains("record 7"));
    assert_eq!(
        st.payload(8, &D).unwrap().as_ref(),
        whole.to_records()[8].payload
    );
    // the file cut short under the reader
    fs::write(&path, &good[..good.len() / 2]).unwrap();
    let last = whole.len() as u64 - 2;
    let e = st.payload(last, &D).unwrap_err();
    assert_eq!((e.seq, e.kind), (last, PayloadFault::Read));
}

#[test]
fn regression_ft_1913_reads_run_beside_appends() {
    let dir = Dir::new("beside");
    let (mut s, mut whole) = ledger(&dir.0.join("a.seg"));
    let old = released(&s, &whole);
    let first = old.len();
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                for _ in 0..50 {
                    for seq in (0..first as u64).step_by(7) {
                        let want = old.payload(seq, &D).unwrap();
                        assert_eq!(want.len(), old.header(seq).unwrap().plen as usize);
                    }
                }
            });
        }
        for b in 3..40 {
            batch(&mut whole, b * 20, 20);
            persist_new(&mut s, &whole).unwrap();
        }
    });
    assert_reads_back(&released(&s, &whole), &whole);
}

#[test]
fn regression_ft_1913_cutting_back_a_batch_equals_a_replay() {
    let dir = Dir::new("cut");
    let (s, whole) = ledger(&dir.0.join("a.seg"));
    let mut st = released(&s, &whole);
    let keep = st.len() * 2 / 3;
    assert!(!st.truncate_to_batch(keep - 1));
    assert!(!st.truncate_to_batch(st.len() + 1));
    assert_eq!(st.len(), whole.len());
    assert!(st.truncate_to_batch(keep));
    let mut want = replay(&whole.to_records()[..keep], &D).unwrap();
    want.release_payloads(s.payload_source().unwrap());
    // `==` covers the indexes; the newest record differs only in being held
    assert_eq!(st.head(), want.head());
    for seq in 0..keep as u64 {
        assert_eq!(st.payload(seq, &D).unwrap(), want.payload(seq, &D).unwrap());
    }
    // from a state holding everything, the two are equal
    let mut full = whole.clone();
    assert!(full.truncate_to_batch(keep));
    assert_eq!(full, replay(&whole.to_records()[..keep], &D).unwrap());
    assert!(full.truncate_to_batch(0));
    assert_eq!(full, State::new());
}

/// Restart: the file is not touched, the rows rebuilt from it give the same
/// headers and hashes, and the next batch after a restart is written as one
/// appended to the state that never stopped would be.
#[test]
fn regression_ft_1913_a_restart_keeps_the_file_and_every_header() {
    let dir = Dir::new("restart");
    let path = dir.0.join("a.seg");
    let (s, mut whole) = ledger(&path);
    drop(s);
    let before = fs::read(&path).unwrap();
    let mut s = FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    let mut st = load_released(&s, &D).unwrap();
    persist_new(&mut s, &st).unwrap();
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(st.headers().eq(whole.headers()));
    for seq in 0..whole.len() as u64 {
        assert_eq!(st.hash_of(seq), whole.hash_of(seq));
    }
    batch(&mut st, 60, 20);
    batch(&mut whole, 60, 20);
    persist_new(&mut s, &st).unwrap();
    let after = fs::read(&path).unwrap();
    assert_eq!(&after[..before.len()], before);
    assert_eq!(st.head(), whole.head());
    drop(s);
    let s = FileStore::open(&path, SyncPolicy::Always, Recovery::Refuse).unwrap();
    assert_eq!(load(&s, &D).unwrap(), whole);
}
