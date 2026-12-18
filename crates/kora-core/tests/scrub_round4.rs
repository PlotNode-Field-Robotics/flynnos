//! Scrubber leak fixes, round 4 (FT-824): a secret glued to a literal `\n`
//! escape, a base64 AWS key id in a path segment, and a quoted random value
//! after the word `secret`. Every secret here is a synthetic canary.

use kora_core::scrub::Scrubber;

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

fn pem_line(body: &str) -> String {
    format!(
        "cert: \"-----BEGIN CERTIFICATE-----\\n{body}\\n-----END CERTIFICATE-----\", host: \"cert.example\""
    )
}

#[test]
fn b64_secret_after_an_escaped_newline_goes() {
    let out = clean(&pem_line("hafeGeQXBbxUtMJkbNQkpXwquezqm9loOJKYBJ=="));
    assert!(!out.contains("hafeGeQ"), "{out}");
    assert!(!out.contains("KYBJ"), "{out}");
    assert!(out.contains("host: \"cert.example\""), "{out}");
}

#[test]
fn hex_secret_after_an_escaped_newline_goes() {
    let out = clean(&pem_line("83d386ded8d28c864f5fbd896901b54e858bc0bc"));
    assert!(!out.contains("83d386de"), "{out}");
    assert!(!out.contains("858bc0bc"), "{out}");
}

#[test]
fn hex_basic_auth_after_an_escaped_newline_goes() {
    // hex of the base64 of `forgesn0d:Z6YL9nnFUlKvM6uy`.
    let hex = "5a6d39795a32567a626a426b4f6c6f3257557735626d35475657784c646b303264586b3d";
    let out = clean(&pem_line(hex));
    assert!(!out.contains("5a6d3979"), "{out}");
    assert!(!out.contains("646b3032"), "{out}");
}

#[test]
fn hex_url_credentials_after_an_escaped_newline_goes() {
    // hex of `postgres://forgenud3:<password>@canary.forge.invalid/x`.
    let hex = "706f7374677265733a2f2f666f7267656e7564333a4663757769627a63667a746e5a42664f436e54654063616e6172792e666f7267652e696e76616c69642f78";
    let out = clean(&pem_line(hex));
    assert!(!out.contains("706f7374"), "{out}");
    assert!(!out.contains("63616e6172"), "{out}");
}

#[test]
fn escaped_return_and_tab_count_too() {
    for esc in ["\\r", "\\t", "\\n"] {
        let line = format!("body={esc}83d386ded8d28c864f5fbd896901b54e858bc0bc{esc}end");
        let out = clean(&line);
        assert!(!out.contains("83d386de"), "{line} -> {out}");
    }
}

#[test]
fn known_token_shapes_after_an_escaped_newline_go() {
    let gh = "ghp_aB3dE6gH9jK2mN5pQ8sT1vW4yZ7cF0hJ3kL6";
    let out = clean(&format!("x \"a\\n{gh}\\nb\""));
    assert!(!out.contains("aB3dE6"), "{out}");
    let out = clean("x \"a\\nAKIAFRGELVJ8V5O854I4\\nb\"");
    assert!(!out.contains("FRGELVJ8"), "{out}");
}

#[test]
fn base64_aws_key_id_in_a_path_goes_in_any_directory() {
    // base64 of the synthetic id `ASIAFRGELVJ8V5O854I4`.
    let b = "QVNJQUZSR0VMVko4VjVPODU0STQ=";
    for dir in ["/private/", "/var/www/html/", "/srv/keys/"] {
        let out = clean(&format!("request: \"GET {dir}{b}.pem\""));
        assert!(!out.contains("QVNJQUZS"), "{dir} -> {out}");
        assert!(out.contains(".pem"), "{out}");
        assert!(out.contains(dir), "{dir} -> {out}");
    }
}

#[test]
fn a_random_value_after_the_word_secret_goes_quoted_or_not() {
    let v = "tqzYGJZxNolxQDgZvnuuifBJbhsQYcuoCd";
    for line in [
        format!("LOG: database access granted with secret '{v}'"),
        format!("LOG: database access granted with secret \"{v}\""),
        format!("LOG: database access granted with secret {v}"),
        format!("token '{v}' accepted"),
    ] {
        let out = clean(&line);
        assert!(!out.contains("tqzYGJ"), "{line} -> {out}");
        assert!(!out.contains("QYcuoCd"), "{line} -> {out}");
    }
}

// ---------------------------------------------------------------- over-redaction guards

#[test]
fn ordinary_text_near_the_new_rules_is_kept() {
    for line in [
        "a: \"line one\\nline two\"",
        "path \\nginx/conf.d/default.conf loaded",
        "see /private/var/folders/ExampleServiceConfigurationLoader for details",
        "the secret 'ExampleServiceConfigurationLoader' was loaded",
        "token ExampleServiceConfigurationFactory ready",
        "secret rotation completed for the nightly job",
        "token 'abc' rejected",
    ] {
        assert_eq!(clean(line), line);
    }
}
