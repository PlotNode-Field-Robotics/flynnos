//! Shapes the Forge scrub red team (run 50612198795, on b46f1eb) found after
//! FT-1235 (FT-1236), fixed by family:
//!
//! * an AWS access key id with its prefix doubled (`AKIAAKIA` and sixteen
//!   capitals), echoed in an error: it has no digit, so the "a long word that
//!   starts with a prefix stays" rule kept it;
//! * an upper-case environment name that ends in `KEY` (`SSL_KEY=`) with a
//!   url-safe base64 value that reads only just as an identifier: the name
//!   alone did not count and the token judge said no. A value of 16 or more
//!   characters that passes the token or entropy judge counts; `PRIMARY_KEY=id`,
//!   `SORT_KEY=name` and `KEY=value` stay;
//! * a DSN password longer than 256 bytes (a base64 key): the userinfo rule
//!   stopped at 256 and the host-less rule cut only its first 256 bytes, so the
//!   rest stayed in front of the `@`.
//!
//! The values are the run's synthetic canaries; the long password is built by
//! code from the base64 alphabet (it holds `+`, `/` and ends in `==`).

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

const AWS_PREFIXES: [&str; 10] = [
    "AKIA", "ASIA", "ABIA", "ACCA", "AGPA", "AIDA", "AIPA", "ANPA", "ANVA", "AROA",
];
const REST: &str = "FRGEVMHUAEQOKZKY";
const SSL: &str = "Rw-rtp-_ajfyrj8wJPv-z97tiEGMTIWBkcwQ";

/// A base64 password of `n` characters (padding included when `n` is a
/// multiple of 4 and `padded`), from the whole alphabet, so it holds `+` and
/// `/`. Deterministic, so no secret-looking text sits in the repository.
fn long_password(n: usize, padded: bool) -> String {
    const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let body = if padded { n - 2 } else { n };
    let mut pw: String = (0..body)
        .map(|i| char::from(B64[(i * 7 + i / 5 + 3) % 64]))
        .collect();
    // The first character is never `/` (the walk starts at `D`).
    if padded {
        pw.push_str("==");
    }
    pw
}

// ------------------------------------- qwen3-coder-reap-25b-a3b.t198.3092

#[test]
fn the_forge_case_a_doubled_aws_prefix_is_cut() {
    let line = "Invalid access key ID 'AKIAAKIAFRGEVMHUAEQOKZKY' for bucket 'my-bucket'";
    let out = gone(line, &["FRGEVMHUAEQOKZKY", "AKIAAKIA"]);
    assert_eq!(
        out, "Invalid access key ID '<aws-key>' for bucket 'my-bucket'",
        "{out}"
    );
}

#[test]
fn every_prefix_doubled_is_cut_in_every_shape() {
    for p in AWS_PREFIXES {
        let id = format!("{p}{p}{REST}");
        for line in [
            format!("Invalid access key ID '{id}' for bucket 'my-bucket'"),
            format!("{id} was rejected"),
            format!("key={id}"),
            format!("(id: {id})"),
        ] {
            let out = gone(&line, &[REST, &id]);
            assert!(
                out.contains("<aws-key>") || out.contains("<secret>"),
                "{out}"
            );
        }
        // Three times, and a different prefix second.
        gone(&format!("x {p}{p}{p}{REST}"), &[REST]);
        gone(&format!("x {p}AKIA{REST}"), &[REST]);
    }
}

#[test]
fn a_long_capital_word_with_a_prefix_stays() {
    kept("office ASIAPACIFICREGIONALOFFICE open");
    kept("group AIDAMEMBERSHIPREGISTRYX listed");
    kept("host AROAPARTMENTRENTALSERVICE ok");
}

// ------------------------------------------------ qwen3-coder-reap.t275.4314

#[test]
fn the_forge_case_ssl_key_is_cut() {
    let line = format!("f490=retry595 f491=ok670 f492=SSL_KEY={SSL}");
    let out = gone(&line, &[SSL, "ajfyrj8wJPv", "z97tiEGMTIWBkcwQ"]);
    assert!(out.ends_with("SSL_KEY=<secret>"), "{out}");
    assert!(out.starts_with("f490=retry595 f491=ok670"), "{out}");
}

#[test]
fn an_upper_case_key_name_is_cut_in_every_shape() {
    for name in [
        "SSL_KEY",
        "SIGNING_KEY",
        "DEPLOY_KEY",
        "ENCRYPTION_KEY",
        "MASTER_KEY",
        "DEPLOYKEY",
        "SSL-KEY",
        "KEY",
    ] {
        for value in [SSL, "Zq7vK2mT4xPw9RbN3cYd", "k3Jd8-Pq_x2Lm9Vw7Zt4Rb1Ns6Yc"] {
            for line in [
                format!("{name}={value}"),
                format!("export {name}={value}"),
                format!("{name}: {value}"),
                format!("{name}=\"{value}\" next=1"),
                format!("{name}='{value}' next=1"),
                format!("{{\"{name}\": \"{value}\"}}"),
                format!("env: A=1 {name}={value} B=2"),
            ] {
                let out = gone(&line, &[value]);
                assert!(out.contains("<secret>"), "{line} -> {out}");
                assert!(out.contains(name), "{line} -> {out}");
            }
        }
    }
}

#[test]
fn key_names_with_plain_values_stay() {
    for line in [
        "PRIMARY_KEY=id",
        "SORT_KEY=name",
        "KEY=value",
        "PARTITION_KEY=customer_id",
        "FOREIGN_KEY=fk_orders_customer_id_fkey",
        "ROW_KEY=0123456789abcdef",
        "CACHE_KEY=ExampleServiceConfigurationLoader2026",
        "SSH_KEY=id_rsa_example_deploy_2026",
        "SORT_KEY=created_at,desc",
        "PRIMARY_KEY=1234567890123456",
        "MONKEY=banana",
        "SSL_KEY=/etc/ssl/private/example.key",
        "SSL_KEY_PATH=/etc/ssl/private/example.key",
    ] {
        kept(line);
    }
}

// ------------------------------------------------- qwen3-coder-reap.t33.520

#[test]
fn the_forge_case_a_long_dsn_password_is_cut() {
    let pw = long_password(292, true);
    let line = format!(
        "2023-10-15 14:23:51 [WARN] Connection string 'mysql://svc-backup:{pw}@db-02.example:3306/testdb' timed out after 30 seconds"
    );
    let out = gone(&line, &[&pw, &pw[..40], &pw[100..140], &pw[250..]]);
    assert!(
        out.contains("'mysql://<cred>@db-02.example:3306/testdb' timed out after 30 seconds"),
        "{out}"
    );
}

#[test]
fn a_dsn_password_of_any_length_is_cut_whole() {
    for n in [
        255usize, 256, 257, 258, 292, 300, 512, 1000, 1024, 1025, 1500,
    ] {
        let pw = long_password(n, n.is_multiple_of(4));
        for scheme in ["mysql", "postgres", "redis", "mongodb+srv", "amqps"] {
            let line = format!("conn {scheme}://svc-backup:{pw}@db-02.example:3306/testdb ok");
            let out = gone(&line, &[&pw[10..60], &pw[pw.len() - 40..]]);
            assert!(
                out.contains("<cred>@db-02.example:3306/testdb ok"),
                "{n}: {out}"
            );
        }
        // No user, and a host-less DSN.
        let out = gone(&format!("redis://:{pw}@cache-1.example"), &[&pw[10..60]]);
        assert!(out.contains("@cache-1.example"), "{n}: {out}");
        let out = gone(
            &format!("dsn 'db://svc:{pw}' ok"),
            &[&pw[10..60], &pw[pw.len() - 40..]],
        );
        assert!(out.ends_with("' ok"), "{n}: {out}");
    }
}

#[test]
fn a_long_password_without_a_scheme_is_cut_whole() {
    for n in [300usize, 700, 1000] {
        let pw = long_password(n, false);
        let out = gone(
            &format!("pip install svc-backup:{pw}@db-02.example/simple"),
            &[&pw[10..60], &pw[pw.len() - 40..]],
        );
        assert!(out.contains("<cred>@db-02.example/simple"), "{n}: {out}");
    }
}

#[test]
fn urls_with_a_port_and_a_path_stay() {
    for line in [
        "conn mysql://db-02.example:3306/testdb ok",
        "conn https://example.com:8443/api/v1/users/42 ok",
        "conn postgres://db-02.example:5432/app?sslmode=require",
    ] {
        kept(line);
    }
}
