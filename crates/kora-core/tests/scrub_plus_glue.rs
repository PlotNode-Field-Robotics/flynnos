//! A hex or base64 secret followed with no space by `+`, `/` or `=` is still
//! cut (FT-1212, Forge scrub red team). All values here are synthetic.

use kora_core::scrub::Scrubber;

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

/// The four secrets Forge run 50540308828 leaked (canaries): 48 hex, hex of a
/// base64 text, 32 hex, hex of a JWT.
const HEX48: &str = "2e17d8980eb00e9198a1179bd1d0536b31a39aa2334f2967";
const ENC_B64: &str =
    "466b6b617337564e55694734714c6d2b65436f4a38732f576f65516d355862775a7656434f586773795843563d";
const HEX32: &str = "901e09afdfbab53987eff6b954d431c7";
const ENC_JWT: &str = "65794a68624763694f694a49557a49314e694973496e523563434936496b705856434973496d74705a434936496d5a76636d646c4c574e68626d467965534a392e65794a7a645749694f694a6d62334a6e5a53316a59573568636e6b694c434a7164476b694f694a5a57455a4265575273536b647a656c4d694c434a6c654841694f6a51784d4449304e4451344d4442392e4b6371706d4d546337527463564f4574546d4776644d763870665977516538576c6f7568594e575553356b";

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
    cut(&format!("{P1}{ENC_B64}+{A1}"), ENC_B64);
}

#[test]
fn hex_encoded_jwt_before_a_plus_is_cut() {
    cut(&format!("{P2}{ENC_JWT}+{A2}"), ENC_JWT);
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
