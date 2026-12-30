//! Scrub some of the hardest texts from many threads, then stay alive, so the
//! memory the scrubber keeps can be measured (`vmmap`, `heap`, `ps`).
//!
//! `cargo run --release -p kora-core --example scrub_memory -- 16`
//! (no argument: 1, then 4, then 16 threads). The text is made up.
//!
//! A second number sets the DFA cache limit in bytes (FT-1913), to compare
//! the speed and memory of two limits on one machine:
//! `... --example scrub_memory -- 1 262144` and `-- 1 2097152`.

use std::time::{Duration, Instant};

use kora_core::scrub::{Scrubber, cache_sets, set_dfa_cache_bytes};

/// Resident memory of this process in KiB (0 where there is no `/proc`).
fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|t| {
            let line = t.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
            line.split_whitespace().next()?.parse().ok()
        })
        .unwrap_or(0)
}

/// Times the long texts and the short lines a service sees, after one warm-up
/// round, on this thread's own scrubbing thread.
fn speed(texts: &[String]) {
    let line = "Jan 01 00:00:00 host sshd[1]: Accepted publickey for someone from 192.0.2.7";
    let long = |rounds| {
        for _ in 0..rounds {
            for text in texts {
                std::hint::black_box(Scrubber::new().clean(text));
            }
        }
    };
    long(1);
    let start = Instant::now();
    long(50);
    let long_ms = start.elapsed().as_millis();
    let start = Instant::now();
    let mut scrubber = Scrubber::new();
    for _ in 0..50_000 {
        std::hint::black_box(scrubber.clean(line));
    }
    println!(
        "long texts x50: {long_ms} ms; 50000 short lines: {} ms; rss {} KiB",
        start.elapsed().as_millis(),
        rss_kib()
    );
}

fn texts() -> Vec<String> {
    [
        "curl -u admin:Sup3rS3cret h; ",
        "a'b\"c\\ password=x1 ",
        "bob@example.com 192.0.2.7 2001:db8::1 00:00:5e:00:53:01 ",
        "Ab3dEf6hIj9lMn2pQr5tUv8x/+ ",
        "curl -uuser:pw1 -H 'Authorization: Bearer abc123def456' https://u:p@host.example/x?token=1 ",
        "ünïcödé wörds /home/someone/file.txt é@é.example ",
    ]
    .iter()
    .map(|part| part.repeat(16 * 1024 / part.len()))
    .collect()
}

fn main() {
    let asked: Option<usize> = std::env::args().nth(1).and_then(|a| a.parse().ok());
    if let Some(bytes) = std::env::args().nth(2).and_then(|a| a.parse().ok()) {
        set_dfa_cache_bytes(bytes);
    }
    let texts = texts();
    speed(&texts);
    for threads in asked.map_or_else(|| vec![1, 4, 16], |n| vec![n]) {
        let start = Instant::now();
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| {
                    for text in &texts {
                        std::hint::black_box(Scrubber::new().clean(text));
                    }
                });
            }
        });
        println!(
            "{threads} threads: {:?}, {} set(s) of caches, rss {} KiB; process {} waits 10 s",
            start.elapsed(),
            cache_sets(),
            rss_kib(),
            std::process::id()
        );
        std::thread::sleep(Duration::from_secs(10));
    }
}
