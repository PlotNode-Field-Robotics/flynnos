//! Tests aimed at the `scrub.rs` mutants the Forge found surviving in round
//! r202612202230-2ded0b9 (FT-1278 to FT-1286). Each test names the line it
//! guards and the mutant it fails on. Two survivors are equivalent mutants
//! with no test possible (FT-1279 `next_char`, FT-1282 `quoted_word`); the
//! reasons are in the tickets. All secrets are synthetic.

use kora_core::scrub::Scrubber;

fn one(line: &str) -> String {
    Scrubber::new().clean(line)
}

/// `port_like`, `digits > 0` (FT-1280, `>` to `>=`): a password that starts
/// with a character that ends a URL part is still a password, not a port.
#[test]
fn a_password_starting_with_a_url_delimiter_is_not_a_port() {
    for first in ['?', '#', ')', ',', ';', '.'] {
        let secret = format!("{first}hunter2pw");
        let line = format!("connect redis://admin:{secret} now");
        let out = one(&line);
        assert!(!out.contains("hunter2pw"), "{line:?} -> {out:?}");
        assert!(out.contains("redis://<cred>"), "{line:?} -> {out:?}");
    }
}

/// `port_like`, the `&&` after `digits > 0` (FT-1281, `&&` to `||`): digits
/// followed by letters are a password, only digits followed by a URL
/// delimiter are a port.
#[test]
fn a_password_that_starts_with_digits_is_not_a_port() {
    for secret in ["1234abcd", "98765zxcv5", "42x"] {
        let line = format!("connect redis://admin:{secret} now");
        let out = one(&line);
        assert!(!out.contains(secret), "{line:?} -> {out:?}");
    }
    // The port stays: digits alone, or digits then a path.
    assert!(one("connect redis://admin:6379 now").contains("6379"));
    assert!(one("connect redis://admin:6379/0 now").contains("6379"));
}

/// `flag_takes_secret`, `value.len() < rest.len()` (FT-1278, `<` to `<=`):
/// a secret flag with no space after it takes no value. `credentials:` is
/// still redacted whole, the flag is not left behind as the value.
#[test]
fn a_secret_flag_glued_to_what_follows_takes_no_value() {
    let out = one("credentials:--password,x");
    assert!(out.contains("credentials:<secret>"), "{out:?}");
    assert!(!out.contains("--password"), "{out:?}");
    // With a space it is the flag rule's: the value goes.
    let out = one("credentials:--password hunter2pw");
    assert!(!out.contains("hunter2pw"), "{out:?}");
}

/// `quoted_word`, `&&` after `inner.len() > 1` (FT-1283, `&&` to `||`): only
/// a closed quoted word names the pair after it. An unclosed quote does
/// not, so the text after it is not read as a pair.
#[test]
fn an_unclosed_quote_is_not_the_name_of_the_next_pair() {
    // A closed quoted name starts the next pair: its value goes.
    let out = one("note: 'password' : hunter2");
    assert!(!out.contains("hunter2"), "{out:?}");
    // An unclosed one does not (the value is seven characters, too short
    // for the prose rule, so only the pair rule could take it).
    let out = one("note: 'password : hunter2");
    assert!(out.contains("hunter2"), "{out:?}");
}

/// `scheme_credential_end`, the first `||` of the guard (FT-1284, `||` to
/// `&&`): a scheme with no gap before what follows takes no credential.
#[test]
fn a_scheme_word_with_no_gap_takes_nothing_after_it() {
    let out = one("--token \"Bearer\"abc123 tail");
    assert!(!out.contains("Bearer"), "{out:?}");
    assert!(out.contains("abc123 tail"), "{out:?}");
}

/// `scheme_credential_end`, the other `||` of the guard (FT-1284): a flag
/// after the scheme is not its credential.
#[test]
fn a_flag_after_a_scheme_word_is_not_its_credential() {
    let out = one("--token Bearer --x tail");
    assert!(!out.contains("Bearer"), "{out:?}");
    assert!(out.contains("--x tail"), "{out:?}");
}

/// `scheme_credential_end`, the offset `end + rest.len() - cred.len()`
/// (FT-1285, `+` or `-` to `*`) and the whole function (FT-1286, body to
/// `None`): the credential goes, the text after it stays, however wide the
/// gap.
#[test]
fn a_scheme_credential_goes_and_the_tail_stays() {
    for gap in [" ", "   ", "\t "] {
        let line = format!("--token Bearer{gap}zq9x7wv tail");
        let out = one(&line);
        assert!(!out.contains("zq9x7wv"), "{line:?} -> {out:?}");
        assert!(!out.contains("Bearer"), "{line:?} -> {out:?}");
        assert!(out.ends_with(" tail"), "{line:?} -> {out:?}");
    }
    // Text in front moves `end`: a wrong offset shows there too.
    let out = one("run --api --auth Basic   zq9x7wv tail");
    assert!(!out.contains("zq9x7wv"), "{out:?}");
    assert!(out.ends_with(" tail"), "{out:?}");
}
