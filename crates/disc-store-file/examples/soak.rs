//! Soak and recovery drill for DISC on a file store. std only, synthetic data.
//!
//! ```text
//! soak run SECONDS DIR [SEED]   append random batches to DIR/soak.seg for SECONDS,
//!                               reopening, tearing the tail and rolling over as it goes
//! soak verify FILE              open FILE (cutting a torn tail), replay and check it
//! ```
//!
//! It exits 0 when every check held, 1 when one failed (the reason goes to
//! stderr) and 2 on bad usage. The virtual ARCADE workflow runs it inside a
//! 2 GB container, in a `kill -9` loop, and in a QEMU arm64 guest.

#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use disc::{Ctx, Draft, State, Store, append, load, persist, verify_chain};
use disc_sha256::Sha256Digest;
use disc_store_file::{FileStore, Recovery, StoreError, SyncPolicy};

const STREAMS: usize = 16;
const ROLLOVER_RECORDS: usize = 6000;
const REOPEN_EVERY: u64 = 97;
const TEAR_EVERY: u64 = 331;

/// A small deterministic generator (xorshift64*), so a failure can be replayed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| (self.next() >> 24) as u8).collect()
    }
}

#[derive(Default)]
struct Tally {
    batches: u64,
    records: u64,
    reopens: u64,
    torn_cuts: u64,
    torn_garbage: u64,
    rollovers: u64,
}

fn open(path: &Path, recovery: Recovery) -> Result<FileStore, StoreError> {
    FileStore::open(path, SyncPolicy::Always, recovery)
}

fn reload(path: &Path, want: &State) -> Result<FileStore, String> {
    let store = open(path, Recovery::Refuse).map_err(|e| format!("reopen refused: {e}"))?;
    let got = load(&store, &Sha256Digest).map_err(|e| format!("load failed: {e:?}"))?;
    if &got != want {
        return Err("reloaded state differs from the in-memory state".into());
    }
    Ok(store)
}

fn run(secs: u64, dir: &Path, seed: u64) -> Result<Tally, String> {
    fs::create_dir_all(dir).map_err(|e| format!("create dir: {e}"))?;
    let path: PathBuf = dir.join("soak.seg");
    let _ = fs::remove_file(&path);
    let digest = Sha256Digest;
    let mut rng = Rng(seed | 1);
    let mut tally = Tally::default();
    let deadline = Instant::now() + Duration::from_secs(secs);

    let mut store = open(&path, Recovery::Refuse).map_err(|e| format!("open: {e}"))?;
    let mut state = State::new();
    let mut sver = [0u32; STREAMS];
    // The state and stream versions before the newest batch, and the file
    // length before it was written (for the torn-write drill).
    let mut prev: (State, [u32; STREAMS], u64);
    let mut t: i64 = 1_700_000_000_000;

    while Instant::now() < deadline {
        if state.records().len() > ROLLOVER_RECORDS {
            drop(store);
            fs::remove_file(&path).map_err(|e| format!("rollover: {e}"))?;
            store = open(&path, Recovery::Refuse).map_err(|e| format!("rollover open: {e}"))?;
            state = State::new();
            sver = [0; STREAMS];
            tally.rollovers += 1;
        }

        // One batch: up to 8 drafts on distinct streams.
        let n = 1 + rng.below(8);
        let first = rng.below(STREAMS);
        let mut next = sver;
        let mut drafts = Vec::with_capacity(n);
        for i in 0..n {
            let s = (first + i) % STREAMS;
            next[s] += 1;
            let len = rng.below(2048);
            drafts.push(Draft {
                kind: 1 + rng.below(5) as u16,
                sv: 1,
                stream: s as u64,
                sver: next[s],
                label: 1,
                credential: false,
                basis: None,
                payload: rng.bytes(len),
            });
        }
        t += 1 + rng.below(1000) as i64;
        let ctx = Ctx {
            t_src: t,
            tsrc: 1,
            ceiling: 4,
            rules: [0; 32],
            steps: 1,
            signer: 0,
        };
        let new_state =
            append(&state, &drafts, &ctx, &digest).map_err(|e| format!("append refused: {e:?}"))?;
        let before_len = fs::metadata(&path).map_err(|e| e.to_string())?.len();
        persist(&mut store, &state, &new_state).map_err(|e| format!("persist failed: {e:?}"))?;
        prev = (state, sver, before_len);
        state = new_state;
        sver = next;
        tally.batches += 1;
        tally.records += (n + 1) as u64;

        if tally.batches % TEAR_EVERY == 0 {
            drop(store);
            if rng.below(2) == 0 {
                // Garbage after the last whole frame: a torn tail.
                let mut junk = vec![0xFF; 8];
                let extra = 1 + rng.below(40);
                junk.extend(rng.bytes(extra));
                let mut f = OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .map_err(|e| e.to_string())?;
                f.write_all(&junk).map_err(|e| e.to_string())?;
                drop(f);
                expect_torn(&path)?;
                store = open(&path, Recovery::TruncateTornTail)
                    .map_err(|e| format!("truncate recovery failed: {e}"))?;
                tally.torn_garbage += 1;
            } else {
                // The newest frame cut short, as a crash mid-write would leave it.
                let now_len = fs::metadata(&path).map_err(|e| e.to_string())?.len();
                let frame = now_len - prev.2;
                if frame < 2 {
                    return Err("newest frame is shorter than 2 bytes".into());
                }
                let cut = prev.2 + 1 + rng.below(frame as usize - 1) as u64;
                let f = OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .map_err(|e| e.to_string())?;
                f.set_len(cut).map_err(|e| e.to_string())?;
                drop(f);
                expect_torn(&path)?;
                // The cut batch is lost whole; the state rolls back with it.
                state = prev.0.clone();
                sver = prev.1;
                tally.torn_cuts += 1;
                store = open(&path, Recovery::TruncateTornTail)
                    .map_err(|e| format!("truncate recovery failed: {e}"))?;
            }
            let got = load(&store, &digest).map_err(|e| format!("load after tear: {e:?}"))?;
            if got != state {
                return Err("state after a torn tail differs from the expected one".into());
            }
        } else if tally.batches % REOPEN_EVERY == 0 {
            drop(store);
            store = reload(&path, &state)?;
            tally.reopens += 1;
        }
    }

    drop(store);
    let store = reload(&path, &state)?;
    let records = store.len().map_err(|e| e.to_string())?;
    if records != state.records().len() as u64 {
        return Err("record count differs after the final reload".into());
    }
    verify_chain(state.records(), &digest).map_err(|e| format!("chain check failed: {e:?}"))?;
    Ok(tally)
}

/// The file must now end in a torn tail, and `Refuse` must say so.
fn expect_torn(path: &Path) -> Result<(), String> {
    match open(path, Recovery::Refuse) {
        Err(StoreError::TornTail { .. }) => Ok(()),
        Err(e) => Err(format!("expected a torn tail, got: {e}")),
        Ok(_) => Err("expected a torn tail, but the file opened clean".into()),
    }
}

fn verify(path: &Path) -> Result<usize, String> {
    let store = open(path, Recovery::TruncateTornTail).map_err(|e| format!("open: {e}"))?;
    let state = load(&store, &Sha256Digest).map_err(|e| format!("load failed: {e:?}"))?;
    verify_chain(state.records(), &Sha256Digest)
        .map_err(|e| format!("chain check failed: {e:?}"))?;
    Ok(state.records().len())
}

/// Peak resident memory in kB (Linux only; 0 elsewhere).
fn peak_rss_kb() -> u64 {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmHWM:"))
                .and_then(|v| v.split_whitespace().next().and_then(|n| n.parse().ok()))
        })
        .unwrap_or(0)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let usage = || {
        eprintln!("usage: soak run SECONDS DIR [SEED] | soak verify FILE");
        ExitCode::from(2)
    };
    match args.first().map(String::as_str) {
        Some("run") if args.len() >= 3 => {
            let (Ok(secs), seed) = (
                args[1].parse::<u64>(),
                args.get(3).and_then(|s| s.parse::<u64>().ok()).unwrap_or(1),
            ) else {
                return usage();
            };
            let start = Instant::now();
            match run(secs, Path::new(&args[2]), seed) {
                Ok(t) => {
                    println!(
                        "SOAK-RESULT ok batches={} records={} reopens={} torn_cuts={} torn_garbage={} rollovers={} seconds={} peak_rss_kb={}",
                        t.batches,
                        t.records,
                        t.reopens,
                        t.torn_cuts,
                        t.torn_garbage,
                        t.rollovers,
                        start.elapsed().as_secs(),
                        peak_rss_kb()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("SOAK-RESULT fail: {e} (seed {seed})");
                    ExitCode::from(1)
                }
            }
        }
        Some("verify") if args.len() == 2 => match verify(Path::new(&args[1])) {
            Ok(n) => {
                println!("SOAK-VERIFY ok records={n}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("SOAK-VERIFY fail: {e}");
                ExitCode::from(1)
            }
        },
        _ => usage(),
    }
}
