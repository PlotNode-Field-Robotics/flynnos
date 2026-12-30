//! The DFA cache limit changes speed and memory, never what is scrubbed
//! (FT-1913).
//!
//! The patterns are compiled once per process, so each limit gets a process
//! of its own: this test runs itself again with the limit in the environment
//! and compares the whole output. All text here is made up.

use std::process::Command;

use kora_core::scrub::{DFA_CACHE_BYTES, Scrubber, set_dfa_cache_bytes};

const CHILD: &str = "SCRUB_SMALL_CACHE_CHILD";
const MARK: &str = "OUT:";

/// Lines that reach the rules, and long mixtures of them up to the input cap.
fn corpus() -> Vec<String> {
    let parts = [
        "curl -u admin:Sup3rS3cret http://h.example/; ",
        "a'b\"c\\ password=x1y2z3 ",
        "bob@example.com 192.0.2.7 2001:db8::1 00:00:5e:00:53:01 ",
        "Ab3dEf6hIj9lMn2pQr5tUv8x/+Ab3dEf6hIj9lMn2pQr5tUv8x ",
        "curl -uuser:pw1 -H 'Authorization: Bearer abc123def456' https://u:p@host.example/x?token=1 ",
        "ünïcödé wörds /home/someone/file.txt é@é.example ",
        "{\\\"password\\\":\\\"hunter22\\\"} mysql -pVALUE99x db ",
        "-----BEGIN PRIVATE KEY----- c3ludGhldGlj -----END PRIVATE KEY----- ",
        "Cookie: session=abcdef123456; with password Xy7kQ2pLm9 ",
        "sha256:0000000000000000000000000000000000000000000000000000000000000000 ",
        "plain words about a light in the shed that stayed on all night ",
    ];
    let mut out: Vec<String> = parts.iter().map(|p| (*p).to_owned()).collect();
    // each part repeated to the cap, and every part mixed, at several offsets
    out.extend(parts.iter().map(|p| p.repeat(16 * 1024 / p.len())));
    for shift in 0..parts.len() {
        let mut mixed = String::new();
        for (i, p) in parts.iter().cycle().skip(shift).enumerate() {
            if mixed.len() > 15 * 1024 {
                break;
            }
            mixed.push_str(p);
            mixed.push_str(&format!("n{}{shift} ", i * 7919));
        }
        out.push(mixed);
    }
    out
}

/// Every output of the corpus, through one scrubber, as printable lines.
fn scrub_all() -> String {
    let mut s = Scrubber::new();
    corpus()
        .iter()
        .map(|t| format!("{MARK}{:?}\n", s.scrub(t)))
        .collect()
}

fn with_limit(bytes: usize) -> String {
    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "regression_ft_1913_small_caches_scrub_the_same",
            "--nocapture",
        ])
        .env(CHILD, bytes.to_string())
        .output()
        .unwrap();
    assert!(out.status.success(), "limit {bytes}: {out:?}");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .filter_map(|l| l.find(MARK).map(|at| format!("{}\n", &l[at..])))
        .collect()
}

#[test]
fn regression_ft_1913_small_caches_scrub_the_same() {
    if let Ok(bytes) = std::env::var(CHILD) {
        set_dfa_cache_bytes(bytes.parse().unwrap());
        print!("{}", scrub_all());
        return;
    }
    // the regex crate's own limit: how it scrubbed before
    let before = with_limit(2 * 1024 * 1024);
    assert_eq!(before.lines().count(), corpus().len());
    assert!(before.contains("password"), "{before}");
    assert!(!before.contains("Sup3rS3cret"));
    // the limit in use, and one so small that caches are always full
    for bytes in [DFA_CACHE_BYTES, 4 * 1024] {
        let now = with_limit(bytes);
        for (n, (a, b)) in before.lines().zip(now.lines()).enumerate() {
            assert_eq!(a, b, "limit {bytes}, text {n}");
        }
        assert_eq!(now.len(), before.len(), "limit {bytes}");
    }
}
