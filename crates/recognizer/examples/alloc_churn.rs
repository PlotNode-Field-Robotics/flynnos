//! What `recognizer::alloc` saves and costs (FT-1913), on the service's
//! pattern of memory use:
//!
//! 1. many threads make small blocks that live on;
//! 2. half of them are freed, in runs, between runs that stay (items, entries
//!    and records dropped among others);
//! 3. each thread builds a second copy of its structure beside the first and
//!    drops it again (an index rebuild);
//! 4. with `trim` or `tuned`, `malloc_trim(0)`.
//!
//! `RssAnon` is printed after each step. Run each mode twice:
//!
//! `cargo run --release -p recognizer --example alloc_churn -- default`
//! and the same with `arenas`, `trim`, `tuned`. A second number is the run
//! length in blocks (default 64; with 1 no page is ever wholly free).
//!
//! glibc settings in the environment would change what `default` means, so the
//! program starts itself again without them and says so.

use std::hint::black_box;
use std::sync::{Arc, Barrier};
use std::time::Instant;

const THREADS: usize = 8;
const BLOCKS: usize = 100_000;

const SETTINGS: [&str; 5] = [
    "MALLOC_ARENA_MAX",
    "MALLOC_MMAP_THRESHOLD_",
    "MALLOC_TRIM_THRESHOLD_",
    "MALLOC_TOP_PAD_",
    "GLIBC_TUNABLES",
];

/// The number after `name:` in `/proc/self/status`.
fn status(name: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| {
            let line = t.lines().find_map(|l| l.strip_prefix(name))?;
            line.split_whitespace().find_map(|w| w.parse().ok())
        })
        .unwrap_or(0)
}

/// CPU time used by the whole process, in clock ticks (usually 10 ms).
fn cpu_ticks() -> u64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let after = stat.rsplit_once(") ").map_or("", |(_, rest)| rest);
    // fields 14 and 15 (utime, stime), counted from the state, field 3
    after
        .split_whitespace()
        .skip(11)
        .take(2)
        .filter_map(|n| n.parse::<u64>().ok())
        .sum()
}

/// `BLOCKS` blocks of 16 to 495 bytes.
fn build(seed: u64) -> Vec<Option<Vec<u8>>> {
    let mut x = seed * 2_654_435_761 + 1;
    (0..BLOCKS)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            Some(black_box(vec![1u8; 16 + (x % 480) as usize]))
        })
        .collect()
}

fn work(seed: u64, run: usize, step: &Barrier) {
    step.wait();
    let mut kept = build(seed);
    step.wait();
    step.wait();
    for (i, block) in kept.iter_mut().enumerate() {
        if (i / run) % 2 == 1 {
            *block = None;
        }
    }
    step.wait();
    step.wait();
    let second = build(seed + 1_000);
    let large = black_box(vec![1u8; 3 << 20]);
    drop(second);
    drop(large);
    step.wait();
    // hold what is left until the last figure is read
    step.wait();
    black_box(kept);
}

/// Start again without glibc's variables, which are read before `main`.
fn without_settings() {
    let set: Vec<&str> = SETTINGS
        .into_iter()
        .filter(|v| std::env::var_os(v).is_some())
        .collect();
    if set.is_empty() {
        return;
    }
    eprintln!("alloc_churn: starting again without {}", set.join(", "));
    let mut again = std::process::Command::new("/proc/self/exe");
    again.args(std::env::args_os().skip(1));
    for v in set {
        again.env_remove(v);
    }
    let code = again.status().ok().and_then(|s| s.code()).unwrap_or(1);
    std::process::exit(code);
}

fn main() {
    without_settings();
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_else(|| "tuned".into());
    let run: usize = args
        .next()
        .and_then(|a| a.parse().ok())
        .unwrap_or(64)
        .max(1);
    let (arenas, trim) = match mode.as_str() {
        "default" => (false, false),
        "arenas" => (true, false),
        "trim" => (false, true),
        "tuned" => (true, true),
        other => {
            eprintln!("alloc_churn: {other}: use default, arenas, trim or tuned");
            std::process::exit(2);
        }
    };
    if arenas {
        let out = recognizer::alloc::keep_memory_small();
        assert_eq!(out, recognizer::alloc::Outcome::Set, "the cap was not set");
    }
    let start = Instant::now();
    let step = Arc::new(Barrier::new(THREADS + 1));
    let threads: Vec<_> = (0..THREADS as u64)
        .map(|i| {
            let step = Arc::clone(&step);
            std::thread::spawn(move || work(i, run, &step))
        })
        .collect();
    let mut anon = [0; 3];
    for figure in &mut anon {
        step.wait();
        step.wait();
        *figure = status("RssAnon:");
    }
    let trimming = Instant::now();
    let released = trim && recognizer::alloc::give_back();
    let trim_us = trimming.elapsed().as_micros();
    println!(
        "mode={mode} run={run} anon_kb built={} half_freed={} rebuilt={} end={} released={released} trim_us={trim_us} wall_ms={} cpu_ticks={}",
        anon[0],
        anon[1],
        anon[2],
        status("RssAnon:"),
        start.elapsed().as_millis(),
        cpu_ticks(),
    );
    step.wait();
    for t in threads {
        let _ = t.join();
    }
}
