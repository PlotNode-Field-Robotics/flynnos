//! The password rules read a whole line, so their work has to grow with its
//! length and no faster: each of the worst shapes at 1 MiB (device output is
//! cut there). A quadratic path would not finish; CI's log names each test's
//! time.

use kora_core::scrub::{cut_password_values, cut_secret_values};

const MIB: usize = 1 << 20;

fn both(line: &str) {
    assert!(!cut_password_values(line).is_empty());
    assert!(!cut_secret_values(line).is_empty());
}

fn repeated(piece: &str) {
    both(&piece.repeat(MIB / piece.len()));
}

/// A long run, then many flags that look back at it.
fn behind(front: &str) {
    both(&format!("{front}{}", "-a x ".repeat(MIB / 10)));
}

#[test]
fn one_mib_of_pairs() {
    repeated("password=ab,");
}

#[test]
fn one_mib_of_short_pairs() {
    repeated("db_pass=ab,");
}

#[test]
fn one_mib_of_queries() {
    repeated("?password=ab");
}

#[test]
fn one_mib_of_open_quotes() {
    repeated("password=a\"b,");
}

#[test]
fn one_mib_of_escaped_quotes() {
    repeated("\\\"password\\\":\\\"a ");
}

#[test]
fn one_mib_of_cookies() {
    repeated("cookie:a ");
}

#[test]
fn one_mib_of_cookie_lists() {
    repeated("cookie:[a ");
}

#[test]
fn one_mib_of_keys_in_keys() {
    repeated("secret=api_key=\"");
}

#[test]
fn one_mib_of_chains() {
    repeated("token: ");
}

#[test]
fn one_mib_of_flags() {
    repeated("--password x ");
}

#[test]
fn one_mib_of_plain_flags() {
    repeated("-a x ");
}

#[test]
fn one_mib_of_logins() {
    repeated("curl -u a:b1 ");
}

#[test]
fn one_mib_of_open_login_quotes() {
    repeated("curl -u \"a:b ");
}

#[test]
fn one_mib_of_substitutions() {
    repeated("curl $(x -u a:b ");
}

#[test]
fn one_mib_of_registry() {
    repeated("docker login -u a:b1 ; ");
}

#[test]
fn one_mib_of_encoded() {
    repeated("password%3Dab%20");
}

#[test]
fn one_mib_of_not_ascii() {
    repeated("pässword=é ");
}

#[test]
fn one_mib_of_one_word() {
    repeated("a");
}

#[test]
fn one_mib_of_flags_behind_blanks() {
    behind(&format!("|{}", " ".repeat(MIB / 2)));
}

#[test]
fn one_mib_of_flags_behind_a_long_word() {
    behind(&format!("sudo {} ", "x".repeat(MIB / 2)));
}

#[test]
fn one_mib_value_without_a_blank() {
    both(&format!("password={}", "a".repeat(MIB)));
}
