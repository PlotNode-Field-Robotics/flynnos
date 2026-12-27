//! A word such as `token:` or `secret:` in front of a key made the scrubber
//! take the key's name for the secret and leave the value (FT-1943). Every
//! value is made up.

use kora_core::scrub::{Scrubber, cut_password_values, cut_secret_values};

/// Made up: no token shape, and short enough that only the key rules hide it.
fn value() -> String {
    ["plover", "Nqy5", "-juniper!"].concat()
}

fn one(line: &str) -> String {
    Scrubber::new().clean(line)
}

/// No piece of `v` is left in the line, by any of the three ways in.
fn gone(line: &str, v: &str) -> String {
    let out = one(line);
    for got in [&out, &cut_secret_values(line)] {
        for needle in [v, &v[..6], &v[v.len() - 8..]] {
            assert!(!got.contains(needle), "{needle:?} in {got:?} ({line:?})");
        }
    }
    out
}

/// The six shapes of the ticket. The key's name stays readable.
#[test]
fn the_value_goes_and_the_name_stays() {
    let v = value();
    for (line, want) in [
        (
            format!("invalid token: \"user_token\": \"{v}"),
            "invalid token: \"user_token\": \"<secret>",
        ),
        (
            format!("escaped secret: \"x-api-key\": \"{v}"),
            "escaped secret: \"x-api-key\": \"<secret>",
        ),
        (
            format!("creating secret: \"api-key\" = \"{v}"),
            "creating secret: \"api-key\" = \"<secret>",
        ),
        (
            format!("with secret: 'secret_key': '{v}"),
            "with secret: 'secret_key': '<secret>",
        ),
        (
            format!("unescaped secret: password = {v}"),
            "unescaped secret: password = <secret>",
        ),
        (
            format!("with credentials: \\\"password\\\": \\\"{v}"),
            "with credentials: \\\"password\\\": \\\"<secret>",
        ),
    ] {
        assert_eq!(gone(&line, &v), want, "{line}");
    }
}

#[test]
fn close_variants_hide_the_value() {
    let v = value();
    let words = [
        "token",
        "secret",
        "credentials",
        "password",
        "auth",
        "cookie",
        "api_key",
    ];
    let names = [
        "user_token",
        "x-api-key",
        "secret_key",
        "password",
        "clientSecret",
        "DBPASSWORD",
        "pw",
        "db_pass",
        "psk",
    ];
    // (quote in front of the name and value, quote behind)
    let quotes = [("\"", "\""), ("'", "'"), ("\\\"", "\\\""), ("", "")];
    for word in words {
        for name in names {
            for (open, close) in quotes {
                for sep in [": ", " = ", "=", ":"] {
                    for end in [close, ""] {
                        let line = format!("bad {word}: {open}{name}{close}{sep}{open}{v}{end}");
                        gone(&line, &v);
                    }
                }
            }
        }
    }
}

#[test]
fn two_pairs_and_nested_text_hide_every_value() {
    let v = value();
    let w = ["basalt", "Hvh7", "-orchid?"].concat();
    for line in [
        format!("invalid token: \"user_token\": \"{v}\", escaped secret: \"x-api-key\": \"{w}\""),
        format!("secret: password = {v} token: secret_key = {w}"),
        format!("secret: token: \"user_token\": \"{v}\" then secret: pass: {w}"),
        format!("secret: token: password = {v} and pw: password = {w}"),
        format!("{{\"error\":\"bad secret: \\\"api_key\\\": \\\"{v}\\\"\",\"token\":\"{w}\"}}"),
        format!("{{\"secret\": {{\"token\": \"{v}\", \"note\": \"secret: password = {w}\"}}}}"),
    ] {
        gone(&line, &v);
        gone(&line, &w);
    }
    // An upper-case `..KEY` name, known by what its value looks like.
    let key = ["Xk9QzPm4", "Rt7WvB2n"].concat();
    let out = gone(&format!("with secret: SIGNING_KEY = {key}"), &key);
    assert_eq!(out, "with secret: SIGNING_KEY = <secret>");
}

/// The server's password rules alone have the same trap.
#[test]
fn the_password_rules_alone_keep_the_name_and_cut_the_value() {
    let v = value();
    for line in [
        format!("unescaped secret: password = {v}"),
        format!("secret: \"pw\": \"{v}\""),
        format!("password: db_pass = {v}"),
    ] {
        let out = cut_password_values(&line);
        assert!(!out.contains("Nqy5"), "{out} ({line})");
    }
}

/// The value may be on the next line.
#[test]
fn a_quoted_name_at_the_end_of_a_line_takes_the_next_one() {
    let v = value();
    let mut s = Scrubber::new();
    let first = s.clean("with secret: 'secret_key': ");
    assert_eq!(first, "with secret: 'secret_key': ");
    let second = s.clean(&format!("{v} done"));
    assert!(!second.contains("Nqy5"), "{second}");
}

/// A value that really follows the first word still goes, also one that
/// ends in a secret word.
#[test]
fn a_value_right_after_the_first_word_still_goes() {
    let v = value();
    for line in [
        format!("token: {v}"),
        format!("token: {v}: rejected"),
        format!("secret: \"{v}\" = old"),
        format!("secret = {v} : expired"),
    ] {
        gone(&line, &v);
    }
    // Real names with a digit group are still names.
    for name in ["oauth2_token", "s3_secret_key"] {
        let out = gone(&format!("bad secret: {name} = {v}"), &v);
        assert_eq!(out, format!("bad secret: {name} = <secret>"));
    }
    for secret in ["Summer2024secret", "xK9mQ2pLr7TvToken"] {
        for line in [
            format!("password: {secret} : rejected"),
            format!("password: \"{secret}\": rejected"),
        ] {
            let out = one(&line);
            assert!(!out.contains(secret), "{out} ({line})");
        }
    }
}

/// Unit, service, container, path and host names do not change: nothing
/// secret follows these words.
#[test]
fn lines_with_nothing_secret_behind_the_word_are_as_before() {
    for (line, want) in [
        (
            "secret: loaded from vault.service",
            "secret: <secret> from vault.service",
        ),
        (
            "token: refreshed by token-refresh.service on web01.example",
            "token: <secret> by token-refresh.service on web01.example",
        ),
        (
            "secret: mounted at /run/secrets/db_password in app-db-1",
            "secret: <secret> at /run/secrets/db_password in app-db-1",
        ),
        ("token: hostname: web01", "token: <secret> web01"),
        ("credentials: access_key:", "credentials: <secret>"),
        ("secret: password", "secret: <secret>"),
        ("secret: password = ", "secret: <secret> = "),
    ] {
        assert_eq!(one(line), want, "{line}");
    }
    for line in [
        "Started systemd-ask-password-console.service",
        "password.service: Deactivated successfully.",
        "unit token.socket = listening",
        "container app-secret-1: started",
    ] {
        assert_eq!(one(line), line);
    }
}
