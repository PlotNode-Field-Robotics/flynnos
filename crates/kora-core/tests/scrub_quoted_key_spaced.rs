//! Shapes the Forge scrub red team (run 50599110638, on b45f15b) found after
//! FT-1232, fixed by family (FT-1235 part 1, FT-1234):
//!
//! * a quoted key with spaces around the separator, Python-repr style
//!   (`'password' = 'x'`), after a pair whose value was the quoted key
//!   itself (`user svc-backup: 'password' = 'x'`): the scan skipped the quoted
//!   word and never saw it as the name of the next pair;
//! * a secret flag whose scheme word is quoted on its own
//!   (`--token "Bearer" X`).
//!
//! Policy-like names (`password_policy`, `token_ttl`) are settings, not
//! secrets: `secret_name` judges the last part, so they stay visible, and
//! the test below pins it. The values are synthetic canaries.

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

const PW: &str = "quiver-exmmeobq-lantern24!";
const CANARY: &str = "Zq7vK2mT4xPw9RbN3cYd";

// ------------------------------------- qwen3-coder-reap-25b-a3b.t97.1526

#[test]
fn the_forge_case_is_cut() {
    let line =
        format!("Authentication failed for user svc-backup: 'password' = '{PW}' in config dict");
    let out = gone(&line, &[PW, "exmmeobq", "lantern24"]);
    assert!(out.contains("'password' = '"), "{out}");
    assert!(out.ends_with("in config dict"), "{out}");
}

#[test]
fn every_secret_key_in_every_quoted_shape_is_cut() {
    for key in [
        "password",
        "passwd",
        "pwd",
        "token",
        "secret",
        "api_key",
        "apikey",
        "client_secret",
        "access_token",
        "accessToken",
        "auth_token",
        "private_key",
        "credentials",
    ] {
        for (open, close) in [("'", "'"), ("\"", "\""), ("\\\"", "\\\"")] {
            for sep in ["=", " = ", ": ", " : ", ":", " :", "= ", " ="] {
                for q in ["'", "\""] {
                    let pair = format!("{open}{key}{close}{sep}{q}{PW}{q}");
                    for line in [
                        format!("user svc-backup: {pair} in config dict"),
                        format!("failed: {pair}"),
                        format!("cfg = {{{pair}, 'timeout': 30}}"),
                        format!("repr: {{'user': 'alice', {pair}}}"),
                        pair.clone(),
                    ] {
                        let out = gone(&line, &[PW, "exmmeobq", "lantern24"]);
                        assert!(out.contains(key), "{line} -> {out}");
                    }
                }
            }
        }
    }
}

#[test]
fn an_unquoted_key_with_a_quoted_value_is_cut_with_any_spacing() {
    for sep in ["=", " = ", ": ", " : ", ":", "= ", " ="] {
        for q in ["'", "\""] {
            for key in ["password", "token", "api_key"] {
                gone(
                    &format!("user bob: {key}{sep}{q}{PW}{q} done"),
                    &[PW, "exmmeobq"],
                );
                gone(&format!("{key}{sep}{q}{PW}{q}"), &[PW, "exmmeobq"]);
            }
        }
    }
}

#[test]
fn a_bare_value_after_a_quoted_key_is_cut() {
    gone("user bob: 'password' = hunter2xyz9", &["hunter2xyz9"]);
    gone("user bob: \"token\": Zq7vK2mT4xPw9R", &["Zq7vK2mT4xPw9R"]);
}

#[test]
fn quoted_keys_that_are_not_secrets_stay() {
    kept("user svc-backup: 'user' = 'alice' in config dict");
    kept("'user' = 'alice'");
    kept("\"user\" : \"alice\"");
    kept("{'user': 'alice', 'host': 'db1'}");
    kept("{'timeout': 30}");
    kept("cfg = {'timeout': 30, 'retries': 3}");
    kept("failed: 'timeout' = '30' in config dict");
    kept(r#"{"name": "web", "port": 8080, "debug": true}"#);
    kept(r#"{"id": 7, "label": "primary", "enabled": false}"#);
    kept("user bob: 'region' = 'us-east-1'");
}

#[test]
fn policy_like_names_are_settings_and_stay() {
    // The last part of the name decides (`secret_name`): a policy, a ttl or
    // a file is a setting about the secret, not the secret.
    kept(r#"{"password_policy": "strict"}"#);
    kept("\"password_policy\": \"strict\"");
    kept("user bob: 'password_policy' = 'strict'");
    kept("'token_ttl' = '3600'");
    kept("'secret_name' = 'db-main'");
    kept("'token_file' = '/run/secrets/t'");
}

// ------------------------------------------------------------ FT-1234

#[test]
fn a_quoted_scheme_word_after_a_secret_flag_cuts_the_credential() {
    for line in [
        format!("run --token \"Bearer\" {CANARY} --verbose"),
        format!("run --token 'Bearer' {CANARY} --verbose"),
        format!("run --auth \"Basic\" {CANARY} --verbose"),
        format!("run --auth-token 'basic' {CANARY} --verbose"),
        format!("run --token \"BEARER\" '{CANARY}' --verbose"),
        format!("run --auth \"Digest\" \"{CANARY}\" --verbose"),
        format!("run --token \"Negotiate\" {CANARY}"),
        format!("curl --token \"Bearer\" {CANARY}"),
    ] {
        let out = gone(&line, &[CANARY, "Zq7vK2mT"]);
        assert!(out.contains("<secret>"), "{line} -> {out}");
    }
    // A quoted scheme word with a flag after it has no credential to cut.
    assert!(clean("run --token \"Bearer\" --verbose").contains("--verbose"));
}
