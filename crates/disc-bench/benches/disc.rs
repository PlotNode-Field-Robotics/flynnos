//! DISC benchmarks. Run: `cargo bench -p disc-bench` (criterion).
//!
//! What they show:
//! - `append/in_place` stays flat as the ledger grows; `append/pure_clone`
//!   (the old behaviour, the pure `append`) grows with it. That gap is why
//!   writers should call `append_in_place`.
//! - `lookup/*`: the indexes are `O(log n)`.
//! - `replay` and `load`: whole-ledger cost.
//! - `file_store/*`: append and sync policies on a real file.

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use disc::{Store, append, append_in_place, load, persist_new, replay, replay_owned};
use disc_bench::{ctx, draft, ledger};
use disc_sha256::Sha256Digest as D;
use disc_store_file::{FileStore, Recovery, SyncPolicy};
use std::hint::black_box;
use std::time::Duration;

const SIZES: [u64; 3] = [1_000, 10_000, 50_000];

fn bench_append(c: &mut Criterion) {
    let mut g = c.benchmark_group("append");
    for n in SIZES {
        let base = ledger(n, 64);
        let next = [draft(n, 64)];
        g.bench_with_input(BenchmarkId::new("in_place", n), &n, |b, _| {
            // The ledger keeps growing during the run; one extra record per
            // iteration is not enough to move the result.
            let mut st = base.clone();
            let mut i = n;
            b.iter(|| {
                let d = [draft(i, 64)];
                append_in_place(&mut st, &d, &ctx(i as i64), &D).unwrap();
                i += 1;
            });
        });
        g.bench_with_input(BenchmarkId::new("pure_clone", n), &n, |b, _| {
            b.iter(|| black_box(append(&base, &next, &ctx(n as i64), &D).unwrap()));
        });
        g.bench_with_input(BenchmarkId::new("refused_rollback", n), &n, |b, _| {
            let mut st = base.clone();
            // the second draft is stale: the first is pushed, then undone
            let bad = [draft(n, 64), draft(0, 64)];
            b.iter(|| black_box(append_in_place(&mut st, &bad, &ctx(n as i64), &D).unwrap_err()));
        });
    }
    g.finish();
}

fn bench_lookup(c: &mut Criterion) {
    let mut g = c.benchmark_group("lookup");
    for n in SIZES {
        let st = ledger(n, 64);
        let mid = st.len() as u64 / 2;
        let h = *st.hash_of(mid).unwrap();
        g.bench_with_input(BenchmarkId::new("by_seq", n), &n, |b, _| {
            b.iter(|| black_box(st.record(black_box(mid))));
        });
        g.bench_with_input(BenchmarkId::new("by_hash", n), &n, |b, _| {
            b.iter(|| black_box(st.record_by_hash(black_box(&h))));
        });
        g.bench_with_input(BenchmarkId::new("stream_records", n), &n, |b, _| {
            b.iter(|| black_box(st.stream_records(black_box(5)).count()));
        });
        g.bench_with_input(BenchmarkId::new("kind_seqs", n), &n, |b, _| {
            b.iter(|| black_box(st.seqs_of_kind(black_box(2)).len()));
        });
    }
    g.finish();
}

fn bench_replay(c: &mut Criterion) {
    let mut g = c.benchmark_group("replay");
    g.sample_size(10);
    for n in [1_000u64, 10_000] {
        let st = ledger(n, 64);
        g.throughput(Throughput::Elements(st.len() as u64));
        g.bench_with_input(BenchmarkId::new("borrowed", n), &n, |b, _| {
            b.iter(|| black_box(replay(st.records(), &D).unwrap()));
        });
        g.bench_with_input(BenchmarkId::new("owned", n), &n, |b, _| {
            b.iter_batched(
                || st.records().to_vec(),
                |rs| black_box(replay_owned(rs, &D).unwrap()),
                BatchSize::LargeInput,
            );
        });
    }
    g.finish();
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("disc-bench-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d.join(name)
}

fn bench_file_store(c: &mut Criterion) {
    let mut g = c.benchmark_group("file_store");
    g.sample_size(10);
    g.measurement_time(Duration::from_secs(5));
    let policies = [
        ("always", SyncPolicy::Always),
        (
            "batched_32",
            SyncPolicy::Batched {
                max_batches: 32,
                max_delay: Duration::from_secs(1),
            },
        ),
        ("manual", SyncPolicy::Manual),
    ];
    for (name, policy) in policies {
        g.throughput(Throughput::Elements(200));
        g.bench_function(BenchmarkId::new("append_200_batches", name), |b| {
            b.iter_batched(
                || {
                    let p = tmp(&format!("w-{name}.seg"));
                    let _ = std::fs::remove_file(&p);
                    (FileStore::open(&p, policy, Recovery::Refuse).unwrap(), p)
                },
                |(mut store, p)| {
                    let mut st = disc::State::new();
                    for i in 0..200u64 {
                        append_in_place(&mut st, &[draft(i, 64)], &ctx(i as i64), &D).unwrap();
                        persist_new_no_sync(&mut store, &st);
                    }
                    store.sync().unwrap();
                    drop(store);
                    let _ = std::fs::remove_file(p);
                },
                BatchSize::PerIteration,
            );
        });
    }
    // reopen: scan + replay of a 5000-batch file
    let p = tmp("reopen.seg");
    let _ = std::fs::remove_file(&p);
    {
        let mut store = FileStore::open(&p, SyncPolicy::Manual, Recovery::Refuse).unwrap();
        persist_new(&mut store, &ledger(5_000, 64)).unwrap();
    }
    g.bench_function("open_and_load_5000_batches", |b| {
        b.iter(|| {
            let s = FileStore::open(&p, SyncPolicy::Manual, Recovery::Refuse).unwrap();
            black_box(load(&s, &D).unwrap())
        });
    });
    let _ = std::fs::remove_file(&p);
    g.finish();
}

/// Write the newest batch of `st` the way `persist_new` does, but leave the
/// syncing to the store's policy (`persist_new` also calls `Store::sync`,
/// which would hide the policy).
fn persist_new_no_sync(store: &mut FileStore, st: &disc::State) {
    let have = store.len().unwrap() as usize;
    let batch: Vec<Vec<u8>> = st.records()[have..]
        .iter()
        .map(|r| r.encode().unwrap())
        .collect();
    store.append_batch(&batch).unwrap();
}

criterion_group!(
    benches,
    bench_append,
    bench_lookup,
    bench_replay,
    bench_file_store
);
criterion_main!(benches);
