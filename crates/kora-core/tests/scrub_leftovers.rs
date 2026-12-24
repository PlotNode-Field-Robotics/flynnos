//! What the login rewrite (#1014) left (FT-1869). Synthetic data only.

use std::time::{Duration, Instant};

use kora_core::scrub::{Scrubber, cut_password_values, cut_secret_values};

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

fn gone(line: &str, part: &str) {
    let out = clean(line);
    assert!(!out.contains(part), "{line} -> {out}");
}

/// 1. A separator inside a quoted argument ends no login.
#[test]
fn a_quoted_separator_and_command_end_no_login() {
    for line in [
        r#"curl -H "x | sort" -u admin:qzv h"#,
        r#"curl -H 'x; docker run' -u admin:qzv h"#,
        r#"curl -H "x && sudo" -u admin:qzv h"#,
        r#"curl -H "x;sort" -u admin:qzv h"#,
        r#"curl -H "a \" | sort" -u admin:qzv h"#,
        r#"curl -H '$(sort' -u admin:qzv h"#,
        r#"curl -H "a curl | sort" -u admin:qzv h"#,
        r#"can't reach: curl -H "x | sort" -u admin:qzv h"#,
        r#"sh -c 'curl -H "x | sort" -u admin:qzv h'"#,
        r#"{\"cmd\":\"curl -H \\\"x | sort\\\" -u admin:qzv h\"}"#,
    ] {
        gone(line, "qzv");
        let out = cut_password_values(line);
        assert!(!out.contains("qzv"), "{line} -> {out}");
    }
}

/// 2. A password's symbol in front of `@host` takes the whole token.
#[test]
fn a_short_token_before_a_host_keeps_no_front() {
    for tok in [
        ["Summer2024", "!pass"].concat(),
        ["Summer2024", "!"].concat(),
        ["qzv", "$wrd"].concat(),
        ["Qzv", "#x9"].concat(),
    ] {
        let out = clean(&format!("login {tok}@host.example ok"));
        assert_eq!(out, "login <secret>@host.example ok", "{tok}");
    }
}

/// 3. A login goes on over a continued line, in one text or call by call.
#[test]
fn a_login_goes_on_over_a_continued_line() {
    gone("curl https://h.example \\\n  -u admin:qzv", "qzv");
    gone("docker login \\\n  -u admin:qzv", "qzv");
    let mut s = Scrubber::new();
    s.scrub_stream("a", "curl -s https://h.example \\");
    s.scrub_stream("b", "something else");
    s.scrub_stream("a", "  -H 'X-A: 1' \\");
    let out = s.scrub_stream("a", "  -u admin:qzv").text;
    assert_eq!(out, "  -u admin:<secret>");
    // The line after the last one is on its own.
    let line = "docker run -u app:grp img";
    assert_eq!(s.scrub_stream("a", line).text, line);
}

/// 4. and 5. Another command after the login's keeps its user and group.
#[test]
fn another_command_after_a_login_stays() {
    for line in [
        "curl h; timeout 5 docker run -u app:grp img",
        "curl h; then docker run -u app:grp img",
        "curl h; FOO=1 sudo -u app:grp ls",
        "curl h ;docker run -u app:grp img",
        "curl h;docker run -u app:grp img",
        "curl h&&sudo -u app:grp ls",
        "curl h && env A=b nice -n 10 docker run -u app:grp img",
        "curl h && git push -u origin:main",
        r#"msg="curl h"; docker run -u app:grp img"#,
        r#"wget -q -U "agent:x" h"#,
        r#"curl h; wget -U "agent:x" h"#,
    ] {
        assert_eq!(clean(line), line);
    }
    gone("curl -U proxy:qzv h", "qzv");
    gone("wget h; curl -U proxy:qzv h", "qzv");
    gone("wget --user=admin:qzv h", "qzv");
}

/// 6. What stands in front of a password key in front of `@host` is judged.
#[test]
fn a_random_front_of_a_password_key_goes() {
    let head = ["zq7vk2mt", "!4xpwgcXk"].concat();
    let line = format!("{head};pw=abc@x.de");
    let out = clean(&line);
    assert!(
        !out.contains("zq7vk") && !out.contains("4xpw") && !out.contains("abc"),
        "{line} -> {out}"
    );
    assert!(clean("db=1;pw=abc@x.de").starts_with("db=1;pw="));
}

/// 7. A password key is no user in front of a host.
#[test]
fn a_password_key_and_value_before_a_host_take_the_path() {
    let pw = ["Qzv", "7wrbn"].concat();
    for key in ["pw", "pass", "db_password"] {
        let line = format!("x {key}:{pw}@host.example/TailPart ok");
        let out = clean(&line);
        assert_eq!(out, format!("x {key}:<secret> ok"), "{line}");
    }
}

/// Long hostile lines stay quick: the time grows with the length.
#[test]
fn very_long_hostile_lines_are_scrubbed_quickly() {
    let started = Instant::now();
    for piece in [
        "curl \" ; | && ;docker $( ' \\\" wget then FOO=1 -u a:b ",
        ";sort|su&&ps -u a:b ",
        "a!;pw=x@y.de; -u a:b ",
        "pw:abcdefg@x.de/ -u \"a:b ",
        "curl -u a:b \\\n",
    ] {
        let line = format!("curl {}", piece.repeat(200_000 / piece.len()));
        let mut s = Scrubber::new();
        s.scrub(&line);
        cut_password_values(&line);
    }
    assert!(started.elapsed() < Duration::from_secs(60));
}

/// Ways a login line is written: the command, then what surrounds a middle
/// argument that holds a separator which is none, then the login flag. No
/// secret may show, whatever the combination.
#[test]
fn no_combination_of_forms_shows_a_secret() {
    // (what stands in front of the arguments, what stands behind them)
    let commands = [
        ("curl", ""),
        ("/usr/bin/curl", ""),
        (r#""curl""#, ""),
        ("'curl'", ""),
        (r#""/usr/bin/curl""#, ""),
        (r#"echo "run curl""#, ""),
        ("can't reach: curl", ""),
        (r#"can't reach: "curl""#, ""),
        ("exit 1: cmd=curl", ""),
    ];
    let middles = [
        "",
        r#"-H "x | sort""#,
        r#"-H 'x | sort'"#,
        r#"-H "x;sort""#,
        r#"-H 'x;sudo'"#,
        r#"-H "x&&docker""#,
        r#"-H "x; then sort""#,
        r#"-H "x && sudo""#,
        r#"-H "it's | sort""#,
        r#"-H "it's;sudo""#,
        r"-d a=x\;sort",
        r"-d a=x\|sort",
        r"-d a=x\;sudo",
        r"-d x\; sort",
        r"-d x \; sort",
        r"-d x \| sort",
        "-d a=x;sort",
        "-d x; echo",
    ];
    let secrets = [
        "qzv".to_string(),
        ["Zq7vK2mT", "4xPw9RbN"].concat(),
        ["Sup3r", "S3cret!"].concat(),
    ];
    let mut shown = Vec::new();
    let mut check = |line: String, secret: &str| {
        for out in [clean(&line), cut_password_values(&line)] {
            if out.contains(secret) {
                shown.push(format!("{line} -> {out}"));
            }
        }
    };
    for secret in &secrets {
        let flags = [
            format!("-u admin:{secret}"),
            format!("-uadmin:{secret}"),
            format!("--user=admin:{secret}"),
            format!("--user admin:{secret}"),
            format!("--proxy-user admin:{secret}"),
        ];
        for flag in &flags {
            for middle in middles {
                for (front, back) in commands {
                    check(format!("{front} {middle} {flag} h{back}"), secret);
                }
                // inside `sh -c`, with the other quote
                let quote = if middle.contains('\'') { '"' } else { '\'' };
                if middle != "-d x; echo" && !(middle.contains('\'') && middle.contains('"')) {
                    check(
                        format!("sh -c {quote}curl {middle} {flag} h{quote}"),
                        secret,
                    );
                }
            }
            // an argv list
            let argv_flag = flag.replacen(' ', r#"", ""#, 1);
            for middle in [
                "x | sort",
                "x;sort",
                "x; then sort",
                "x && sudo",
                "it's | sort",
            ] {
                check(
                    format!(r#"["curl", "-H", "{middle}", "{argv_flag}", "h"]"#),
                    secret,
                );
            }
        }
    }
    // a stray apostrophe on each side makes the quotes pair up wrongly
    for secret in &secrets {
        for flag in [
            format!("-u admin:{secret}"),
            format!("-uadmin:{secret}"),
            format!("--user=admin:{secret}"),
        ] {
            for middle in [
                "-H 'a;sudo'",
                "-H 'a;docker'",
                "-H 'a&&sudo'",
                "-H 'a|sudo'",
                "-H 'a; then sudo'",
                "-H 'a; env sort'",
                "-H 'a; git'",
                "-H 'a; journalctl'",
                "-H 'a;sudo ls'",
            ] {
                check(
                    format!("can't run curl {middle} {flag} h, didn't work"),
                    secret,
                );
            }
        }
        check(
            format!("can't run curl -H 'a; wget' -U admin:{secret} h, didn't work"),
            secret,
        );
    }
    assert!(
        shown.is_empty(),
        "{} shown: {:#?}",
        shown.len(),
        &shown[..shown.len().min(40)]
    );
}

/// The worst patterns on a line of 16 KiB, the longest one scrubbed, twenty
/// times each: the test's own duration in CI over twenty is the cost.
fn twenty_times(piece: &str) {
    let line = format!("curl {}", piece.repeat(16 * 1024 / piece.len()));
    let line = &line[..line.len().min(16 * 1024)];
    let started = Instant::now();
    for _ in 0..20 {
        Scrubber::new().scrub(line);
    }
    assert!(started.elapsed() < Duration::from_secs(60));
}

#[test]
fn sixteen_kib_of_quotes() {
    twenty_times(r#""a' "b" 'c" -u x:y "#);
}

#[test]
fn sixteen_kib_of_curl() {
    twenty_times("curl -u a:b ;curl ");
}

#[test]
fn sixteen_kib_of_separators() {
    twenty_times("x; | && ;docker || sudo -u a:b curl ");
}

#[test]
fn sixteen_kib_of_login_flags() {
    twenty_times("-u a:b ");
}

#[test]
fn sixteen_kib_of_backslashes() {
    twenty_times(r#"\\\\\\" \\; -u \"a:b\\\" "#);
}

/// A line over the password rules' cap is cut where no value is half shown.
#[test]
fn a_very_long_line_is_cut_without_showing_half_a_value() {
    let secret = ["Sup3r", "S3cret"].concat();
    // each form starts just before the cap and ends after it
    for form in [
        format!("password=\"correct {secret} horse\""),
        format!("password='{secret} {secret}'"),
        format!("{{\\\"password\\\":\\\"two {secret} words\\\"}}"),
        format!("https://user:{secret}{secret}@host.example/"),
    ] {
        for before in [8, 14, 20, 26, 32] {
            let pad = "word ".repeat((16 * 1024 - before) / 5);
            let line = format!("{pad}{form} {}", "tail ".repeat(50_000));
            for out in [cut_password_values(&line), cut_secret_values(&line)] {
                assert!(
                    !out.contains("Sup3rS3"),
                    "{form} {before}: {}",
                    &out[out.len() - 80..]
                );
                assert!(out.len() < 17 * 1024, "{}", out.len());
                assert!(out.ends_with("<secret>"), "{form}");
            }
        }
    }
}
