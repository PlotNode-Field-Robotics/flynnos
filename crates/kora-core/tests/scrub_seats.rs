//! However many threads scrub, the pattern caches are made for two of them,
//! the long and the short scrubbing thread (each set is tens of MB). One test:
//! the count is the process's.

use kora_core::scrub::{
    Scrubber, cache_sets, cut_password_values, cut_secret_values, looks_secret,
};

fn lines() -> Vec<String> {
    let password = ["Sup3r", "S3cret"].concat();
    vec![
        format!("curl -u admin:{password} https://host.example"),
        format!("password={password} from bob@example.com at 192.0.2.7"),
        "started getty@tty1.service".to_string(),
        "x".repeat(20_000),
    ]
}

fn everything() -> Vec<String> {
    let mut out = Vec::new();
    for line in lines() {
        let scrubbed = Scrubber::new().scrub(&line);
        out.push(format!("{} {}", scrubbed.text, scrubbed.truncated_bytes));
        out.push(cut_secret_values(&line));
        out.push(cut_password_values(&line));
        out.push(looks_secret(&line).to_string());
    }
    out
}

#[test]
fn many_threads_share_two_sets_of_caches() {
    let want = everything();
    assert!(want[0].contains("<secret>"), "{}", want[0]);
    std::thread::scope(|s| {
        for _ in 0..16 {
            s.spawn(|| assert_eq!(everything(), want));
        }
    });
    for _ in 0..16 {
        std::thread::scope(|s| {
            s.spawn(|| assert_eq!(everything(), want));
        });
    }
    assert_eq!(cache_sets(), 2);
}
