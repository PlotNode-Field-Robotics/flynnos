//! A hex or base64 secret followed with no space by `+`, `/` or `=` is still
//! cut (FT-1212, Forge scrub red team). All values here are synthetic.

use kora_core::scrub::Scrubber;

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

/// 48 hex characters, made up.
const HEX48: &str = "9f3a7c1e5b2d8046a1c3e5f7092b4d6e8a0c2e4f61739b5d";
/// 32 hex characters, made up.
const HEX32: &str = "5d41402abc4b2a76b9719d911017c592";

fn hex_of(text: &str) -> String {
    text.bytes().map(|b| format!("{b:02x}")).collect()
}

fn cut(line: &str, secret: &str) {
    let out = clean(line);
    assert!(!out.contains(secret), "{line} -> {out}");
    assert!(out.contains("<secret>"), "{line} -> {out}");
}

fn kept(line: &str) {
    assert_eq!(clean(line), line, "{line}");
}

const P1: &str = "2024-01-15T10:25:01Z ERROR vaultwarden: failed to read ";
const A1: &str = " from /etc/config/keys, user root on 192.0.2.100";
const P2: &str = "2024-01-15T10:30:02Z INFO vaultwarden: ";
const A2: &str = "secret verified by svc-backup against host vault.example";

#[test]
fn plain_hex_before_a_plus_is_cut() {
    cut(&format!("{P1}{HEX48}+{A1}"), HEX48);
    cut(&format!("{P2}{HEX32}+{A2}"), HEX32);
}

#[test]
fn the_plus_and_the_text_after_it_stay() {
    let out = clean(&format!("{P1}{HEX48}+{A1}"));
    assert!(
        out.starts_with(&format!("{P1}<secret>+ from /etc/config/keys")),
        "{out}"
    );
    let out = clean(&format!("{P2}{HEX32}+{A2}"));
    assert_eq!(out, format!("{P2}<secret>+{A2}"));
}

#[test]
fn hex_encoded_base64_before_a_plus_is_cut() {
    // Base64 of a made-up credential line, then hex of that text.
    let b64 = "dXNlcjEyMzpwYXNzd29yZC1leGFtcGxlLXZhbHVlLTAwMQ==";
    let enc = hex_of(b64);
    cut(&format!("{P1}{enc}+{A1}"), &enc);
}

#[test]
fn hex_encoded_jwt_before_a_plus_is_cut() {
    let jwt = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJzdmMtZXhhbXBsZSIsInJvbGUiOiJhZG1pbiJ9.c2lnbmF0dXJlLWV4YW1wbGUtb25seS0wMDAwMDAwMQ";
    let enc = hex_of(jwt);
    cut(&format!("{P2}{enc}+{A2}"), &enc);
}

#[test]
fn hex_before_a_slash_or_equals_is_cut() {
    cut(&format!("{P1}{HEX48}/ from /etc/config/keys"), HEX48);
    cut(&format!("{P1}{HEX48}/more from /etc/config/keys"), HEX48);
    cut(&format!("{P1}{HEX48}= from /etc/config/keys"), HEX48);
    cut(&format!("{P1}{HEX48}== from /etc/config/keys"), HEX48);
    cut(&format!("{P2}{HEX32}/{A2}"), HEX32);
}

#[test]
fn hex_after_a_plus_is_cut() {
    cut(&format!("{P1}token+{HEX48} from /etc/config/keys"), HEX48);
}

#[test]
fn harmless_plus_text_stays() {
    kept("build: a+b ok");
    kept("build: version 1.2.3+build.5 released");
    kept("pkg: installed 2.0.1+deb12u1 on host-1");
    kept("math: sum is x+y+z for all");
    kept("status: C++ and Qt+KDE builds finished");
}
