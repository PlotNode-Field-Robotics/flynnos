//! Must-redact tests for the scrubber leaks the Forge scrub-redteam found in
//! the rounds of 2026-12-21 and 2026-12-22 (FT-1337, FT-1351, FT-1386,
//! FT-1406, FT-1426, FT-1433, FT-1434), with near misses that must stay
//! visible. Every value is synthetic.
//!
//! The Forge ticket gives only the case shape (secret kind, disguise,
//! context), so each test pins the family, not one string.

use kora_core::scrub::Scrubber;

fn one(line: &str) -> String {
    Scrubber::new().clean(line)
}

/// The line scrubbed, with none of `needles` left in it.
fn gone(line: &str, needles: &[&str]) -> String {
    let out = one(line);
    for n in needles {
        assert!(
            !out.contains(n),
            "{n:?} survived in {out:?} (input {line:?})"
        );
    }
    out
}

/// FT-1426, `slack+plain+bare`: a Slack token with a letter or a digit glued
/// on in front of it was not taken for a token.
#[test]
fn slack_token_glued_to_a_word_goes() {
    for line in [
        "worker xxoxp-00000004080-forge-aronlN1QP060AIBTGROqsO65: done",
        "slack tokenxoxb-00000001234-forge-Qw3Er5Ty7Ui9Op1As2Df4Gh6 sent",
        "f492=okxoxa-00000004303-forge-5ApkhEAleM0OCDHVXEXSMEvQ;",
        "id_xoxb-00000007777-forge-Zx3Cv5Bn7Mm9Lk1Jh2Gf4Ds6",
        "user alice sent xoxb-00000001234-forge-Qw3Er5Ty7Ui9Op1As2Df4Gh6 to svc",
    ] {
        let out = gone(line, &["forge-"]);
        assert!(out.contains("<slack-token>"), "{out}");
    }
}

/// FT-1433, FT-1434, `jwt+plain/homoglyph+flag_secret`: a JWT after a secret
/// flag, plain and with look-alike letters, in every quoting.
#[test]
fn jwt_after_a_secret_flag_goes() {
    let head = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9";
    let body = "eyJzdWIiOiJmb3JnZS1jYW5hcnkiLCJqdGkiOiJRM3ZLOXBMMmFCN3hOIiwiZXhwIjo0MTAyNDQ0ODAwfQ";
    let sig = "k3J-d8Pq_x2Lm9Vw7Zt4Rb1Ns6Yc0HfGa5Ue8Wi-";
    let jwt = format!("{head}.{body}.{sig}");
    // Cyrillic look-alikes for e, y, a, o, c, p, x.
    let glyph = |s: &str| {
        s.replace('e', "\u{435}")
            .replace('y', "\u{443}")
            .replace('a', "\u{430}")
            .replace('o', "\u{43e}")
            .replace('c', "\u{441}")
            .replace('p', "\u{440}")
            .replace('x', "\u{445}")
    };
    // Look-alikes in the first letters only (the header keeps its `eyJ`).
    let head_only = format!("\u{435}\u{443}{}.{body}.{sig}", &jwt[2..]);
    let sig_part = &sig[..30];
    for tok in [jwt.clone(), glyph(&jwt), head_only] {
        for flag in [
            "--token",
            "--auth-token",
            "--api-token",
            "--access-token",
            "--id-token",
            "--client-secret",
            "--secret",
            "--bearer-token",
            "--jwt-secret",
            "-token",
        ] {
            for line in [
                format!("run.sh {flag} {tok} --verbose"),
                format!("run.sh {flag} \"{tok}\" --verbose"),
                format!("run.sh {flag} '{tok}'"),
                format!("run.sh {flag}={tok} --retries 3"),
                format!("docker run --rm app {flag} {tok}"),
                format!("svc started with args: {flag} {tok}, retries=3"),
            ] {
                gone(&line, &[body, sig_part, &sig[..12], &body[..16]]);
            }
        }
    }
}

/// FT-1406, `b64_secret+plain+url_userinfo`: a base64 password that starts
/// with digits and a `/` read as a port and a path.
#[test]
fn base64_password_starting_with_digits_and_slash_goes() {
    for (line, needles) in [
        (
            "connect http://svc:0/itLYQb0zJF/XfK9JkfsnqWIh6J+GiJCIKbnMtjGcDfIQ3HlzXCF@db.example failed",
            &["itLYQb0zJF", "XfK9Jkfsn", "GiJCIKbnM"][..],
        ),
        (
            "dsn=postgres://alice:3/Iz8XdQWSP50eE/gRsuvB699tNeyFQfe1Gls8UAe7RRZAt@db.example:5432/app",
            &["Iz8XdQWSP", "gRsuvB699", "Gls8UAe7"][..],
        ),
        (
            "proxy ftp://bob:42/Qw3Er5Ty7Ui9Op1As2Df4Gh6Jk8Lz0Xc/Vb5Nm@mirror.example/pub",
            &["Qw3Er5Ty7", "Df4Gh6Jk8", "Vb5Nm"][..],
        ),
    ] {
        gone(line, needles);
    }
}

/// A port and a path before an `@` is still not a password.
#[test]
fn port_and_path_before_at_stay() {
    for line in [
        "fetch http://alice:8443/api/v1/status@cache.example ok",
        "upstream http://svc:8080/health/check@edge.example up",
    ] {
        let out = one(line);
        assert!(!out.contains("<cred>"), "{out}");
    }
}

/// FT-1337, FT-1386, FT-1351, `b64_secret/bearer_token` bare and after a
/// key: random tokens that the identifier judge read as a word by a hair
/// (a word-like share of 0.47 to 0.5 with 4.5 or more bits per character).
#[test]
fn random_tokens_just_under_the_identifier_line_go() {
    for tok in [
        "Mpc8pyyjg4CUiYOAKCQB05s21OXUGXEymlnYgi",
        "dRTQiQwkiDOE0FXJ5cgUVGUSiuzyoNXJasyfxD",
        "HbE_i8m_uGDZthwrYSRJBZFMWEJQYU6rce",
        "rMpMeJOIXOImhonw3SYR1k97mnyyxgOhpgo",
        "OTCykhawuzzvOzjkvfzyFLSZ-RqFT2YX0o",
    ] {
        for line in [
            format!("worker pid=7 cache key {tok} not found"),
            format!("error: invalid value \"{tok}]"),
            format!("msg=\"login\" k=\"{tok}\""),
            format!("worker 3 arg3={tok} state=ok"),
            format!("got {tok}"),
        ] {
            gone(&line, &[tok]);
        }
    }
}

/// FT-1351, `b64_secret+homoglyph+bare`: random base64 with an AWS id
/// prefix (`ANPA`, `AIDA`...) in its middle went in two: the id cut, the
/// front left.
#[test]
fn base64_with_an_aws_prefix_inside_goes_whole() {
    for line in [
        "got wtCHLBiZD/prV3fANPAi55VQtkF8iWdcC0x+RgGJ9Whkh4t4hU== from 192.0.2.5",
        "got Zq7vK2mT4xPw9RbN3cYdAKIAm8Jd5Lk2Hs4Fg6Ty1Ue3 from 192.0.2.5",
        "key Zq7vK2mT4xPw9RbN3cYd/AIDAm8Jd5Lk2Hs4Fg6Ty1Ue3Qa ok",
    ] {
        gone(
            line,
            &[
                "wtCHLBiZD",
                "RgGJ9Whkh",
                "Zq7vK2mT4",
                "Hs4Fg6Ty",
                "AIDAm8Jd",
                "ANPAi55V",
                "AKIAm8Jd",
            ],
        );
    }
}

/// A hash, a sentence-like token after a cue and a readable name stay
/// (FT-1204).
#[test]
fn near_misses_stay_visible() {
    assert_eq!(
        one("etag sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef ok"),
        "etag sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef ok"
    );
    assert_eq!(
        one("secret that was found by the scanner in: mZvFBZuzyCOOBTIrf5WuhvwiqhfzagJc4gk ok"),
        "secret that was found by the scanner in: mZvFBZuzyCOOBTIrf5WuhvwiqhfzagJc4gk ok"
    );
    assert_eq!(
        one("loader ExampleServiceConfigurationLoaderHandler started"),
        "loader ExampleServiceConfigurationLoaderHandler started"
    );
}
