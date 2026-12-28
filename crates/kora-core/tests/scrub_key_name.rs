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

/// The six shapes of the ticket. The name goes as it always did, and now
/// the value behind it too.
#[test]
fn the_name_and_the_value_both_go() {
    let v = value();
    for (line, want) in [
        (
            format!("invalid token: \"user_token\": \"{v}"),
            "invalid token: \"<secret>\": \"<secret>",
        ),
        (
            format!("escaped secret: \"x-api-key\": \"{v}"),
            "escaped secret: \"<secret>\": \"<secret>",
        ),
        (
            format!("creating secret: \"api-key\" = \"{v}"),
            "creating secret: \"<secret>\" = \"<secret>",
        ),
        (
            format!("with secret: 'secret_key': '{v}"),
            "with secret: '<secret>': '<secret>",
        ),
        (
            format!("unescaped secret: password = {v}"),
            "unescaped secret: <secret> = <secret>",
        ),
        (
            format!("with credentials: \\\"password\\\": \\\"{v}"),
            "with credentials: \\\"<secret>\\\": \\\"<secret>",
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
    assert_eq!(out, "with secret: <secret> = <secret>");
}

/// The server's password rules alone have the same trap.
#[test]
fn the_password_rules_alone_cut_the_value_behind_the_name() {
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
    assert_eq!(first, "with secret: '<secret>': ");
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
        assert_eq!(out, "bad secret: <secret> = <secret>");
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

/// A name may as well be a password: it is cut as before, and so is what
/// stands behind it.
#[test]
fn a_cut_name_is_cut_with_what_follows_it() {
    for (line, secret, want) in [
        (
            "invalid password: \"open-secret\": authentication failed",
            "open-secret",
            "invalid password: \"<secret>\": <secret> failed",
        ),
        (
            "bad password: \"open-secret\":",
            "open-secret",
            "bad password: \"<secret>\":",
        ),
        (
            "token: Summer24Secret : rejected",
            "Summer24Secret",
            "token: <secret> : <secret>",
        ),
        (
            "auth: \"Summer24-pass\": denied",
            "Summer24-pass",
            "auth: \"<secret>\": <secret>",
        ),
        (
            "token: Xq7-token = expired",
            "Xq7-token",
            "token: <secret> = <secret>",
        ),
        (
            "password: \\\"open-secret\\\": bad",
            "open-secret",
            "password: \\\"<secret>\\\": <secret>",
        ),
        (
            "password: \"secret-key\": denied",
            "secret-key",
            "password: \"<secret>\": <secret>",
        ),
        (
            "token: api_token : expired",
            "api_token",
            "token: <secret> : <secret>",
        ),
        // A nested pair; the word behind the second name goes as well.
        (
            "secret=api_key=\"open-secret\" : x",
            "open-secret",
            "secret=<secret> : <secret>",
        ),
    ] {
        let out = one(line);
        assert_eq!(out, want, "{line}");
        for got in [out.clone(), one(&out), cut_secret_values(line)] {
            assert!(!got.contains(secret), "{got} ({line})");
        }
    }
}

/// The server's password rules alone: the value behind a name that has no
/// rule there goes too.
#[test]
fn the_password_rules_alone_cut_behind_a_name() {
    let v = value();
    assert_eq!(
        cut_password_values(&format!("secret: \"api_key\": {v}")),
        "secret: \"<secret>\": <secret>"
    );
    let out = cut_password_values(&format!("secret: \\\"api_key\\\": \\\"{v}\\\""));
    assert!(!out.contains("Nqy5"), "{out}");
}

/// Twenty pairs on one line, each with its own blanks and quotes: every
/// value goes.
#[test]
fn twenty_pairs_on_one_line_all_go() {
    let mut line = String::new();
    let mut secrets = Vec::new();
    for i in 0..20 {
        let v = format!("plover{i:02}Nqy5-juniper!");
        let gap = " ".repeat(i % 5 + 1);
        let quote = ["\"", "'", "\\\"", ""][i % 4];
        let sep = [":", "="][i % 2];
        line.push_str(&format!(
            "bad secret: {quote}user_token{quote}{gap}{sep}{gap}{quote}{v}{quote}, "
        ));
        secrets.push(v);
    }
    for out in [one(&line), cut_secret_values(&line)] {
        for v in &secrets {
            assert!(!out.contains(&v[..8]), "{v} in {out}");
        }
    }
}

/// A copy of a value longer than the pattern's cap went by its first 256
/// characters only, and its end stayed (FT-1944).
#[test]
fn every_copy_of_a_long_value_goes_whole() {
    let long = "Ab1".repeat(100);
    for (line, want) in [
        (
            format!("payload: {long}: api_key={long} done"),
            "payload: <secret>: api_key=<secret> done",
        ),
        (
            format!("run -c {long} --env=PASSWORD={long}"),
            "run -c <secret> --env=PASSWORD=<secret>",
        ),
        (
            format!("-d \"body=b64{long}\" password={long}"),
            "-d \"body=b64<secret>\" password=<secret>",
        ),
        (
            format!("seen {long}, with secret {long}"),
            "seen <secret>, with secret <secret>",
        ),
    ] {
        let out = one(&line);
        assert_eq!(out, want);
        assert_eq!(one(&out), want);
    }
}

/// A rule cut part of a value in front of an `@`; all of it goes (FT-1944).
#[test]
fn a_value_cut_in_part_in_front_of_an_at_goes_whole() {
    for (line, want) in [
        (
            "repo @backup.example:Ab3dE/Xk9QzPm4Rt7WvB2n==@s3.backup.example",
            "repo @backup.example:<secret>@s3.backup.example",
        ),
        (
            "kup@192.0.2.103:Ab3dE/Jx4QP7m/Xk9QzPm4Rt7WvB2n@api.example",
            "kup@<ip4:1>:<secret><email>",
        ),
    ] {
        assert_eq!(one(line), want, "{line}");
        assert_eq!(one(want), want);
    }
}

/// Paths, URLs, images, units and hosts in front of an `@` do not change.
#[test]
fn paths_urls_images_units_and_hosts_stay() {
    for line in [
        "path=/srv/data/export@host.example",
        "scp /var/log/app.log backup@nas.example:/mnt/backup",
        "ssh deploy@bastion.example",
        "Started getty@tty1.service",
        "fetch http://alice:8443/api/v1/status@cache.example ok",
        "image: ghcr.example/org/app:1.2@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    ] {
        let out = one(line);
        assert!(
            !out.contains("<secret>") && !out.contains("<cred>"),
            "{line} -> {out}"
        );
    }
}

/// Scrubbing what was scrubbed brings nothing back.
#[test]
fn a_second_pass_shows_nothing_new() {
    let v = value();
    for line in [
        format!("invalid token: \"user_token\": \"{v}"),
        format!("secret: password = {v}"),
        format!("secret: token: password = {v}"),
        format!("secret: \"open-secret\": {v}"),
    ] {
        let once = one(&line);
        let twice = one(&once);
        for got in [once, twice] {
            assert!(!got.contains("Nqy5"), "{got} ({line})");
        }
    }
}

/// Many labels and many `@` on one line still finish quickly.
#[test]
fn hostile_lines_finish_quickly() {
    for piece in [
        "secret: token: ",
        "a/b+c=@",
        "token: open-secret : x ",
        "<email>",
        "password: \"secret\": ",
    ] {
        let line = piece.repeat(16 * 1024 / piece.len());
        let start = std::time::Instant::now();
        one(&line);
        cut_secret_values(&line);
        cut_password_values(&line);
        assert!(
            start.elapsed().as_secs() < 20,
            "{piece}: {:?}",
            start.elapsed()
        );
    }
}

/// What main's scrubber made of these lines, taken from a CI run of its code.
/// Whatever it hid is hidden still: each piece that shows now showed then, in
/// the same order.
#[test]
fn nothing_main_hid_is_shown() {
    for (line, main) in [
        (
            "invalid token: \"user_token\": \"plover-Nqy5\"",
            "invalid token: \"<secret>\": \"plover-Nqy5\"",
        ),
        (
            "escaped secret: \"x-api-key\": \"plover-Nqy5",
            "escaped secret: \"<secret>\": \"plover-Nqy5",
        ),
        (
            "creating secret: \"api-key\" = \"plover-Nqy5\"",
            "creating secret: \"<secret>\" = \"plover-Nqy5\"",
        ),
        (
            "with secret: 'secret_key': 'plover-Nqy5'",
            "with secret: '<secret>': 'plover-Nqy5'",
        ),
        (
            "unescaped secret: password = plover-Nqy5",
            "unescaped secret: <secret> = plover-Nqy5",
        ),
        (
            "with credentials: \\\"password\\\": \\\"plover-Nqy5",
            "with credentials: \\\"<secret>\\\": \\\"plover-Nqy5",
        ),
        (
            "invalid password: \"open-secret\": authentication failed",
            "invalid password: \"<secret>\": authentication failed",
        ),
        (
            "bad password: \"open-secret\":",
            "bad password: \"<secret>\":",
        ),
        (
            "token: Summer24Secret : rejected",
            "token: <secret> : rejected",
        ),
        (
            "auth: \"Summer24-pass\": denied",
            "auth: \"<secret>\": denied",
        ),
        ("token: Xq7-token = expired", "token: <secret> = expired"),
        (
            "password: \\\"open-secret\\\": bad",
            "password: \\\"<secret>\\\": bad",
        ),
        (
            "password: \"secret-key\": denied",
            "password: \"<secret>\": denied",
        ),
        ("token: api_token : expired", "token: <secret> : expired"),
        (
            "secret: \"api_key\": plover-Nqy5",
            "secret: \"<secret>\": plover-Nqy5",
        ),
        ("secret=api_key=\"open-secret\" : x", "secret=<secret> : x"),
        (
            "secret=api_key = \"open-secret\" next",
            "secret=<secret> next",
        ),
        ("secret: api_key: \"open-secret\"", "secret: <secret>"),
        (
            "secret: token: hunter2hunter2 tail",
            "secret: <secret> tail",
        ),
        ("token: hostname: web01", "token: <secret> web01"),
        ("credentials: access_key:", "credentials: <secret>"),
        (
            "with secret: SIGNING_KEY = Xk9QzPm4Rt7WvB2n",
            "with secret: <secret> = <secret>",
        ),
        (
            "bad secret: oauth2_token = plover-Nqy5",
            "bad secret: <secret> = plover-Nqy5",
        ),
        (
            "bad secret: s3_secret_key = plover-Nqy5",
            "bad secret: <secret> = plover-Nqy5",
        ),
        ("password: two words", "password: <secret> words"),
        ("secret: password: two words", "secret: <secret> words"),
    ] {
        for out in [one(line), one(&one(line))] {
            only_shown_by(&out, main);
        }
    }
}

/// What every line of a run scrubs to, with one scrubber.
fn run(lines: &[&str]) -> Vec<String> {
    let mut s = Scrubber::new();
    lines.iter().map(|line| s.clean(line)).collect()
}

/// A value carried behind a cut name is cut after the last pass has read the
/// line, so the line's own key is still there to take its value. A value
/// carried the old way (`db pw=`) is cut as it was, and the last two such
/// runs still show what they showed (a gap of its own).
#[test]
fn a_carried_value_does_not_take_the_next_key() {
    assert_eq!(
        run(&[
            "with secret: 'secret_key': ",
            "db_pass: Hunter2!x",
            "next line"
        ]),
        [
            "with secret: '<secret>': ",
            "<secret> <secret>",
            "next line"
        ]
    );
    assert_eq!(
        run(&[
            "with secret: 'secret_key': ",
            "password: Abc,Def9!",
            "next line"
        ]),
        [
            "with secret: '<secret>': ",
            "<secret> <secret>",
            "next line"
        ]
    );
    assert_eq!(
        run(&[
            "with secret: 'secret_key': ",
            "Cookie: a=1; sid=Zz9kQ4",
            "next line"
        ]),
        [
            "with secret: '<secret>': ",
            "<secret> <secret>",
            "next line"
        ]
    );
    assert_eq!(
        run(&["with secret: \"secret_key\":", "pw: Hunter2!x", "next line"]),
        [
            "with secret: \"<secret>\":",
            "<secret> <secret>",
            "next line"
        ]
    );
    assert_eq!(
        run(&[
            "with secret: 'secret_key': ",
            "X-Api-Key: Zz9kQ4mNp2Rt7W",
            "next line"
        ]),
        [
            "with secret: '<secret>': ",
            "<secret> <secret>",
            "next line"
        ]
    );
    assert_eq!(
        run(&[
            "with secret: 'secret_key': ",
            "plover-Nqy5 done",
            "next line"
        ]),
        ["with secret: '<secret>': ", "<secret> done", "next line"]
    );
    assert_eq!(
        run(&["db pw=", "password: Abc,Def9!", "next line"]),
        ["db pw=", "<secret> <secret>,Def9!", "next line"]
    );
    assert_eq!(
        run(&["db pw=", "db_pass: Hunter2!x", "Zz9kQ4mNp2 done"]),
        ["db pw=", "<secret> Hunter2!x", "Zz9kQ4mNp2 done"]
    );
    assert_eq!(
        run(&[
            "bad credential = \"api_key\":",
            "{pass\": \"Ab0cDef9,Gh8secret-key=\"",
            "Zz9kQ4mNp2 done"
        ]),
        [
            "bad credential = \"<secret>\":",
            "<secret>\": \"<secret>\"",
            "Zz9kQ4mNp2 done"
        ]
    );
    // A pair that is only read once the value carried the old way is gone.
    let got = run(&[
        "SIGNING_KEY=\"Wd3+aB3/xY7zQ9mL2\"db_pass: ",
        "error: pass': 'quiet4wordsecret_key: \"quiet5worddb_pass: ",
    ]);
    assert_eq!(got[1], "<secret> pass': '<secret>");
}

/// The same across lines: what main's scrubber hid in these runs (from a CI
/// run of its code) is hidden still.
#[test]
fn nothing_main_hid_across_lines_is_shown() {
    let runs: &[&[(&str, &str)]] = &[
        &[
            ("with secret: 'secret_key': ", "with secret: '<secret>': "),
            ("db_pass: Hunter2!x", "db_pass: <secret>"),
            ("next line", "next line"),
        ],
        &[
            ("with secret: 'secret_key': ", "with secret: '<secret>': "),
            ("password: Abc,Def9!", "password: <secret>"),
            ("next line", "next line"),
        ],
        &[
            ("with secret: 'secret_key': ", "with secret: '<secret>': "),
            ("Cookie: a=1; sid=Zz9kQ4", "Cookie: <secret>"),
            ("next line", "next line"),
        ],
        &[
            ("with secret: \"secret_key\":", "with secret: \"<secret>\":"),
            ("pw: Hunter2!x", "pw: <secret>"),
            ("next line", "next line"),
        ],
        &[
            ("with secret: 'secret_key': ", "with secret: '<secret>': "),
            ("X-Api-Key: Zz9kQ4mNp2Rt7W", "X-Api-Key: <secret>"),
            ("next line", "next line"),
        ],
        &[
            ("with secret: 'secret_key': ", "with secret: '<secret>': "),
            ("plover-Nqy5 done", "plover-Nqy5 done"),
            ("next line", "next line"),
        ],
        &[
            ("db pw=", "db pw="),
            ("password: Abc,Def9!", "<secret> <secret>,Def9!"),
            ("next line", "next line"),
        ],
        &[
            ("db pw=", "db pw="),
            ("db_pass: Hunter2!x", "<secret> Hunter2!x"),
            ("Zz9kQ4mNp2 done", "Zz9kQ4mNp2 done"),
        ],
        &[
            (
                "bad credential = \"api_key\":",
                "bad credential = \"<secret>\":",
            ),
            (
                "{pass\": \"Ab0cDef9,Gh8secret-key=\"",
                "{pass\": \"<secret>\"",
            ),
            ("Zz9kQ4mNp2 done", "Zz9kQ4mNp2 done"),
        ],
        // Values glued by a comma to a second key, behind a carried value.
        &[
            ("db pw=", "db pw="),
            ("pw: a1,db_pass: Hunter2!x", "<secret> a1,db_pass: <secret>"),
        ],
        &[
            ("db pw=", "db pw="),
            (
                "password: x1,db_pass: Hunter2!x",
                "<secret> <secret>,db_pass: <secret>",
            ),
        ],
    ];
    for lines in runs {
        let input: Vec<&str> = lines.iter().map(|(line, _)| *line).collect();
        for (out, (_, main)) in run(&input).iter().zip(*lines) {
            only_shown_by(out, main);
        }
    }
}

/// Each piece of `out` that shows also shows in `main`, in the same order.
fn only_shown_by(out: &str, main: &str) {
    let shown = main.replace("<secret>", "\0");
    let mut left = shown.as_str();
    for piece in out.split("<secret>") {
        let at = left.find(piece);
        assert!(at.is_some(), "{piece:?} of {out:?}, main: {main:?}");
        left = &left[at.unwrap_or(0) + piece.len()..];
    }
}

/// What a line tells the next one is what main's told it: told more, the
/// third line lost its key and showed its value.
#[test]
fn a_second_pass_tells_the_next_line_nothing_new() {
    let got = run(&[
        "error: sid quiet0word psk':  = y pw': ",
        "pw\" = \" failedsecret-key=quiet1word ",
        "db_pass':quiet2word\": badauth\": \" cookie : quiet3word",
    ]);
    // main's second and third lines
    only_shown_by(&got[1], "<secret>\" = \" failedsecret-key=quiet1word ");
    only_shown_by(&got[2], "db_pass':<secret>\": badauth\": \"<secret>");
}
