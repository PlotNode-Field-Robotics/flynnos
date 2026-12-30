//! What the allocator settings of `recognizer::alloc` cost and save (FT-1913).
//!
//! Many threads allocate and free blocks of mixed sizes, keeping one in
//! sixteen for a while, as a server does. Run it both ways on the same
//! machine and compare:
//!
//! `cargo run --release -p recognizer --example alloc_churn`
//! `cargo run --release -p recognizer --example alloc_churn -- default`

use std::hint::black_box;
use std::time::Instant;

const THREADS: usize = 40;
const ROUNDS: usize = 20_000;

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

fn churn(seed: usize) -> Vec<Vec<u8>> {
    let mut x = seed as u64 * 2_654_435_761 + 1;
    let mut kept = Vec::new();
    for i in 0..ROUNDS {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        // mostly small; now and then a large one, as a JSON answer is
        let len = if i % 500 == 0 {
            200_000 + (x % 2_000_000) as usize
        } else {
            16 + (x % 8_192) as usize
        };
        let block = black_box(vec![1u8; len]);
        if i % 16 == 0 && len < 100_000 {
            kept.push(block);
        }
    }
    kept
}

fn main() {
    let default = std::env::args().any(|a| a == "default");
    let set = !default && recognizer::alloc::keep_memory_small();
    let start = Instant::now();
    let threads: Vec<_> = (0..THREADS)
        .map(|i| std::thread::spawn(move || churn(i)))
        .collect();
    let kept: Vec<_> = threads.into_iter().filter_map(|t| t.join().ok()).collect();
    let held: usize = kept.iter().flatten().map(Vec::len).sum();
    let wall = start.elapsed();
    let busy = status("VmRSS:");
    // free half of what was kept: what stays resident is the allocator's
    let rest: Vec<_> = kept.into_iter().step_by(2).collect();
    println!(
        "tuned={set} wall_ms={} cpu_ticks={} rss_kb_all_kept={busy} rss_kb_half_freed={} kept_kb={}",
        wall.as_millis(),
        cpu_ticks(),
        status("VmRSS:"),
        held / 1024,
    );
    black_box(rest);
}
