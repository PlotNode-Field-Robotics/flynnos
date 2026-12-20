//! Shapes the Forge scrub red team (run 50585007487, on bc79abe) found after
//! FT-1231 (FT-1232), fixed by family:
//!
//! * a secret flag after `Basic` (`--auth-type basic --auth-token x`): the
//!   `Basic <value>` rule took the flag name for its credential and the real
//!   value stayed; flag values are now cut first, and a long flag is judged
//!   by every word in its name, not only the last;
//! * `scheme://user:X` with no `@host` after it;
//! * vendor token prefixes in a loose shape (the prefix and ten or more token
//!   characters), under a harmless key.
//!
//! The values are the run's synthetic canaries.

use kora_core::scrub::Scrubber;

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

fn kept(line: &str) {
    assert_eq!(clean(line), line, "{line}");
}

fn gone(line: &str, secrets: &[&str]) -> String {
    let out = clean(line);
    for secret in secrets {
        assert!(!out.contains(secret), "{line} -> {out}");
    }
    // A second pass changes nothing more.
    assert_eq!(clean(&out), out, "{line} -> {out}");
    out
}

const PLAIN: &str = "saffron-81w32iql-saffron72!";
const ENCODED: &str = "cobalt-61moq5ml-saffron39%21";
const DSN_PW: &str = "orchid-fxfg711r-violet72!";
const SLACK: &str = "xoxb-00000000236-forge-b8n0IUFulTSHUBIi3FH2wGq4";

// ------------------------------------- qwen3-coder-reap-25b-a3b.t292.4582

#[test]
fn a_secret_flag_after_basic_is_cut() {
    let line = format!(
        "npm install --registry https://registry.example.com --auth-type basic --auth-token {PLAIN} --verbose"
    );
    let out = gone(&line, &[PLAIN, "81w32iql", "saffron72"]);
    assert!(out.contains("<secret>"), "{out}");
    assert!(out.ends_with("--verbose"), "{out}");
}

#[test]
fn a_quoted_url_encoded_secret_flag_after_basic_is_cut() {
    let line = format!(
        "npm install --registry https://registry.example.com --auth-type basic --auth-token '{ENCODED}' --verbose"
    );
    let out = gone(&line, &[ENCODED, "61moq5ml", "saffron39"]);
    assert!(out.ends_with("--verbose"), "{out}");
}

#[test]
fn a_secret_flag_is_cut_after_any_word_that_takes_a_value() {
    for before in [
        "basic",
        "Basic",
        "bearer",
        "--auth-type basic",
        "--mode fast",
    ] {
        let line = format!("tool {before} --auth-token {PLAIN} --verbose");
        gone(&line, &[PLAIN, "81w32iql"]);
    }
}

#[test]
fn every_secret_flag_family_member_is_cut_in_every_shape() {
    for name in [
        "token",
        "auth-token",
        "access-token",
        "password",
        "passwd",
        "pwd",
        "secret",
        "client-secret",
        "auth",
        "apikey",
        "api-key",
        "api_key",
        "credential",
        "credentials",
        "private-key",
        "token-value",
        "auth-header",
        "secret-data",
    ] {
        for line in [
            format!("run --{name} {PLAIN} --verbose"),
            format!("run --{name}={PLAIN} --verbose"),
            format!("run --{name} '{PLAIN}' --verbose"),
            format!("run --{name}=\"{PLAIN}\" --verbose"),
            format!("run --{name} '{ENCODED}' --verbose"),
            format!("run --{name}={ENCODED} --verbose"),
        ] {
            let out = gone(&line, &[PLAIN, ENCODED, "81w32iql", "61moq5ml"]);
            assert!(out.contains(&format!("--{name}")), "{line} -> {out}");
            assert!(out.ends_with("--verbose"), "{line} -> {out}");
        }
    }
}

#[test]
fn a_secret_flag_whose_value_is_a_scheme_word_cuts_the_credential_too() {
    const CANARY: &str = "Zq7vK2mT4xPw9RbN3cYd";
    for line in [
        format!("run --token Bearer {CANARY} --verbose"),
        format!("run --auth Basic {CANARY} --verbose"),
        format!("run --auth-token basic {CANARY} --verbose"),
        format!("run --token BEARER '{CANARY}' --verbose"),
        format!("run --auth Digest \"{CANARY}\" --verbose"),
        format!("run --token Negotiate {CANARY}"),
        format!("run --header \"Authorization: Bearer {CANARY}\" --verbose"),
        format!("run -H 'Authorization: Basic {CANARY}' --verbose"),
        format!("run -H \"Authorization: Bearer {CANARY}\""),
    ] {
        gone(&line, &[CANARY, "Zq7vK2mT"]);
    }
    // A scheme word with a flag after it has no credential to cut.
    assert!(clean("run --token Bearer --verbose").contains("--verbose"));
}

#[test]
fn flags_that_name_a_setting_or_a_file_stay() {
    kept("npm install --auth-type basic");
    kept("run --auth-type basic");
    kept("run --token-file /path");
    kept("run --token-file /path --verbose");
    kept("run --password-file /x");
    kept("run --password-file=/x");
    kept("run --secret-name db-main --verbose");
    kept("run --auth-provider google --verbose");
    kept("run --auth-url https://login.example.com --verbose");
    kept("run --token-ttl 3600 --verbose");
    kept("run --author alice --authors 3");
}

// ------------------------------------------------- qwen35-4b.t281.9103

#[test]
fn a_dsn_with_a_password_and_no_host_is_cut() {
    let line = format!(
        "2023-10-27T10:15:37Z [TRACE] traefik: building query for graph.example.com with filter db://alice:{DSN_PW}"
    );
    let out = gone(&line, &[DSN_PW, "fxfg711r", "violet72"]);
    assert!(out.contains("filter db://"), "{out}");
}

#[test]
fn a_host_less_dsn_is_cut_whatever_follows_it() {
    for (line, keep) in [
        (format!("filter db://alice:{DSN_PW}"), "filter db://"),
        (format!("filter db://alice:{DSN_PW} next"), " next"),
        (format!("filter 'db://alice:{DSN_PW}' next"), "' next"),
        (format!("filter \"db://alice:{DSN_PW}\""), "\""),
        (format!("filter redis://:{DSN_PW}"), "redis://"),
        (format!("filter (db://alice:{DSN_PW})"), "filter ("),
        (
            "filter db://alice:orchid-fxfg711r-violet72%21 next".to_string(),
            " next",
        ),
    ] {
        let out = gone(&line, &[DSN_PW, "fxfg711r", "violet72"]);
        assert!(out.contains(keep), "{line} -> {out}");
    }
}

#[test]
fn a_dsn_with_a_password_and_a_host_is_still_cut() {
    let out = gone(
        &format!("db://alice:{DSN_PW}@db.example:5432/app"),
        &[DSN_PW, "fxfg711r"],
    );
    assert!(out.contains("@db.example"), "{out}");
}

#[test]
fn a_port_after_a_host_is_not_a_password() {
    kept("http://host:8080/path");
    kept("db://host:5432/db");
    kept("db://host:5432");
    kept("see http://localhost:3000, then retry");
    kept("see (http://localhost:3000).");
    kept("ping https://example.com:8443/health?x=1");
    kept("jdbc:postgresql://db.example:5432/app");
    kept("file:///C:/data/app.log");
    kept("url=http://${HOST}:${PORT}/x");
}

// ------------------------------------------------- qwen35-4b.t126.6688

#[test]
fn a_slack_token_under_a_harmless_key_is_cut() {
    let line = format!(
        "2023-10-27T14:33:15+00:00 [67890:67890@67890:00000002] [67890] alice@alice.example: INFO: encrypted_payload={SLACK}"
    );
    let out = gone(&line, &[SLACK, "b8n0IUFulTSH", "00000000236"]);
    assert!(out.ends_with("encrypted_payload=<slack-token>"), "{out}");
}

#[test]
fn vendor_tokens_are_cut_in_a_loose_shape_under_any_key() {
    for token in [
        "xoxb-1234567890-abc",
        "xoxa-2-1234567890abcdef",
        "xoxp-1234567890-1234567890-abcdef",
        "xoxo-1234567890-abcdef",
        "xoxs-1234567890-abcdef",
        "xoxr-1234567890-abcdef",
        "ghp_Ab12Cd34Ef56",
        "gho_Ab12Cd34Ef56",
        "ghu_Ab12Cd34Ef56",
        "ghs_Ab12Cd34Ef56",
        "ghr_Ab12Cd34Ef56",
        "github_pat_11ABCDEFG0abc",
        "glpat-Ab12Cd34Ef56",
        "sk-Ab12Cd34Ef56",
        "sk-proj-Ab12Cd34",
        "sk_live_Ab12Cd34Ef56",
        "rk_test_Ab12Cd34Ef56",
        "AKIAZQ7VK2MT4XP",
        "ASIAZQ7VK2MT4XP",
    ] {
        for line in [
            format!("INFO: encrypted_payload={token}"),
            format!("INFO: payload: {token} done"),
            format!("INFO: x=({token})"),
            format!("blob {token}"),
        ] {
            let out = gone(&line, &[token]);
            assert!(out.contains('<'), "{line} -> {out}");
        }
    }
}

#[test]
fn harmless_words_with_a_vendor_look_stay() {
    kept("pip install sk-learn");
    kept("the skeleton asking for help");
    kept("asking about the skill and the task");
    kept("ghost_writer and ghp_ are prefixes");
    kept("AKIA is a prefix, ASIAN markets, AIDAN said hi");
    kept("glpat-x");
}
