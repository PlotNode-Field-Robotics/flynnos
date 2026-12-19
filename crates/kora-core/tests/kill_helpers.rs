//! Exact tests for `looks_secret` and `entropy`, the two public helpers of
//! the scrubber (FT-1170). Each case sits on one side of one boundary; the
//! comment names the boundary. Synthetic data only.

use kora_core::scrub::{entropy, looks_secret};

fn rep(unit: &str, n: usize) -> String {
    unit.repeat(n)
}

#[test]
fn twenty_characters_is_the_shortest_secret() {
    assert!(looks_secret("Zq7vK2mT4xPw9RbN3cYd"));
    assert!(!looks_secret("Zq7vK2mT4xPw9RbN3cY"));
}

#[test]
fn hex_of_32_characters_in_one_case_is_a_secret_whatever_its_entropy() {
    // Lower case, 32 characters, entropy 1.0.
    assert!(looks_secret(&rep("a1", 16)));
    // Upper case, 32 characters.
    assert!(looks_secret(&rep("A1", 16)));
    // One character short of 32: low entropy hex is not enough.
    assert!(!looks_secret(&format!("{}a", rep("a1", 15))));
    assert!(!looks_secret(&format!("{}A", rep("A1", 15))));
    // Twenty characters of low entropy hex.
    assert!(!looks_secret(&rep("a1", 10)));
    assert!(!looks_secret(&rep("A1", 10)));
}

#[test]
fn hex_of_32_characters_in_two_cases_needs_entropy() {
    // Both cases present, so the one-case rule does not apply; with
    // entropy 1.5 or so the second rule says no.
    let t = format!("{}{}", rep("a1", 8), rep("A1", 8));
    assert!(entropy(&t) < 3.0);
    assert!(!looks_secret(&t));
}

#[test]
fn hex_of_20_to_31_characters_needs_entropy_3() {
    // 20 distinct-ish hex characters: 16 symbols, entropy above 3.
    let t = "3f9a1c7e5b2d8046a1f3";
    assert!(entropy(t) >= 3.0, "{}", entropy(t));
    assert!(looks_secret(t));
    assert!(!looks_secret(&rep("a1", 10)));
}

#[test]
fn a_long_part_of_a_token_with_dashes_decides_for_the_whole() {
    let part = "Zq7vK2mT4xPw9RbN3cYdLs8H";
    assert!(looks_secret(&format!("dop_v1_{part}")));
    assert!(looks_secret(&format!("{part}-x")));
}

#[test]
fn entropy_counts_bits_per_character() {
    assert_eq!(entropy(""), 0.0);
    assert_eq!(entropy("aaaa"), 0.0);
    assert!((entropy("abab") - 1.0).abs() < 1e-9);
    assert!((entropy("abcd") - 2.0).abs() < 1e-9);
    assert!((entropy("aabc") - 1.5).abs() < 1e-9);
}
