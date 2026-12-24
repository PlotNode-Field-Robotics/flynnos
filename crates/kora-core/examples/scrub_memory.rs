//! Scrub some of the hardest texts from many threads, then stay alive, so the
//! memory the scrubber keeps can be measured (`vmmap`, `heap`, `ps`).
//!
//! `cargo run --release -p kora-core --example scrub_memory -- 16`
//! (no argument: 1, then 4, then 16 threads). The text is made up.

use std::time::{Duration, Instant};

use kora_core::scrub::{Scrubber, cache_sets};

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
    let texts = texts();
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
            "{threads} threads: {:?}, {} set(s) of caches; process {} waits 10 s",
            start.elapsed(),
            cache_sets(),
            std::process::id()
        );
        std::thread::sleep(Duration::from_secs(10));
    }
}
