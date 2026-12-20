//! Shapes the Forge scrub red team (run 50573031066, on f408746) found after
//! FT-1229 (FT-1231), and the two flag shapes the #833 review found (FT-1230):
//!
//! * a secret key whose value is itself `key="value"` (`secret=api_key="x"`),
//!   also with look-alike letters in the value;
//! * a base64 credential with a `/` in it in front of a host, no scheme;
//! * a long word that mixes Latin letters, Cyrillic or Greek look-alikes and
//!   digits;
//! * a secret flag glued to its key (`credentials:--password x`) and a flag
//!   whose quote is never closed.
//!
//! The values are the run's synthetic canaries.

use kora_core::scrub::Scrubber;

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

fn kept(line: &str) {
    assert_eq!(clean(line), line, "{line}");
}

/// A line that is not a secret: nothing in it becomes `<secret>`.
fn no_secret(line: &str) {
    let out = clean(line);
    assert!(!out.contains("<secret>"), "{line} -> {out}");
}

fn gone(line: &str, secrets: &[&str]) -> String {
    let out = clean(line);
    for secret in secrets {
        assert!(!out.contains(secret), "{line} -> {out}");
    }
    assert!(out.contains("<secret>"), "{line} -> {out}");
    // A second pass changes nothing more.
    assert_eq!(clean(&out), out, "{line} -> {out}");
    out
}

const NESTED: &str = "falcon-73nf5d6d-violet55!";
const PW: &str = "Tr0ub4dor!x";
const B64_A: &str = "P3Szlq598RYVV6I";
const B64_B: &str = "nPVVC0FhxRiSSgOEOiqoRR4gok9hxV";

fn nested_line(value: &str) -> String {
    format!(
        "2023-10-27T14:32:24.789Z level=info host=cache-redis-05.example user=alice msg=config_reload secret=api_key=\"{value}\""
    )
}

// ------------------------------------------- qwen35-4b.t279.9032 / .9038

#[test]
fn a_quoted_value_after_a_nested_key_is_cut() {
    let out = gone(&nested_line(NESTED), &[NESTED, "73nf5d6d", "violet55"]);
    assert!(out.ends_with("msg=config_reload secret=<secret>"), "{out}");
}

#[test]
fn a_nested_key_with_look_alike_letters_in_the_value_is_cut() {
    let value = "quiv\u{435}r-3o1q\u{441}g\u{43e}r-vi\u{43e}let70!";
    let out = gone(
        &nested_line(value),
        &[value, "quiver-3o1qcgor-violet70!", "3o1qcgor", "violet70"],
    );
    assert!(out.contains("secret=<secret>"), "{out}");
}

#[test]
fn a_nested_key_is_cut_whatever_its_quotes_and_spaces() {
    for (line, keep) in [
        (format!("token=password='{PW}' next"), "token=<secret> next"),
        (
            format!("secret=api_key = \"{PW}\" next"),
            "secret=<secret> next",
        ),
        (format!("secret: api_key: \"{PW}\""), "secret: <secret>"),
        // Never closed.
        (format!("secret=api_key=\"{PW}"), "secret=<secret>"),
        // Escaped inside a JSON string.
        (
            format!("{{\"msg\":\"secret=api_key=\\\"{PW}\\\" done\"}}"),
            "secret=<secret> done",
        ),
    ] {
        let out = clean(&line);
        assert!(out.contains(keep), "{line} -> {out}");
        assert!(!out.contains("Tr0ub4dor"), "{line} -> {out}");
        assert_eq!(clean(&out), out, "{line} -> {out}");
    }
}

#[test]
fn harmless_pairs_next_to_each_other_stay() {
    kept("level=info msg=config_reload source=\"disk\" retries=3 mode=\"fast\"");
    kept("msg=loaded name=\"primary\" api_key_file=\"/etc/app/key\" token_file=\"/etc/app/token\"");
    kept("key=value other=thing path=\"/etc/app.conf\"");
    kept("msg=started workers=4 password_hash_algo=\"argon2\"");
    // A key that is itself a secret, with a nested pair that has no quote,
    // was already cut whole.
    let out = clean("secret=api_key=abcdef123456 next");
    assert!(!out.contains("abcdef123456"), "{out}");
}

// ----------------------------------------------- qwen35-4b.t204.7855

#[test]
fn a_base64_credential_in_front_of_a_host_with_no_scheme_is_cut() {
    let line = format!(
        "[1234.567891] WARN: failed to authenticate user alice against {B64_A}/{B64_B}@host-2.example using provided credentials."
    );
    let out = gone(&line, &[B64_A, B64_B]);
    assert!(
        out.contains("against <secret>/<secret>@host-2.example using"),
        "{out}"
    );
}

#[test]
fn another_slashed_credential_in_front_of_a_host_is_cut() {
    let out = gone(
        "connect Qx7Lm2Vn9Ra4Tb/Kd8Wp3Zc@db.example now",
        &["Qx7Lm2Vn9Ra4Tb", "Kd8Wp3Zc"],
    );
    assert!(out.contains("@db.example now"), "{out}");
}

#[test]
fn addresses_with_a_user_and_a_host_stay_apart_from_a_credential() {
    no_secret("ssh deploy@bastion.example");
    no_secret("user@host.example");
    no_secret("clone git@github.com:org/repo done");
    no_secret("scp /var/log/app.log backup@nas.example:/mnt/backup");
    no_secret("rsync -a /srv/data/ admin@nas-01.example:/srv/");
    no_secret("mail from alice.smith@example.org to ops@example.org");
    no_secret("path=/srv/data/export@host.example");
}

// -------------------------------- qwen3-coder-reap-25b-a3b.t290.4534

#[test]
fn a_long_word_of_latin_and_look_alike_letters_is_cut() {
    let token = "4t\u{458}S82H62\u{422}1m\u{455}CWJfv\u{421}\u{421}vfuprfaujv-c";
    let line = format!(
        "{{\"level\":\"DEBUG\",\"timestamp\":1678886405,\"message\":\"Connecting to database at postgresql://db.example.com:5432/mydb using {token} as password\"}}"
    );
    let out = gone(
        &line,
        &[
            token,
            "4tjS82H62T1m",
            "CWJfv",
            "vfuprfaujv",
            "4t\u{458}S82H62",
        ],
    );
    assert!(out.contains("mydb using <secret> as password\"}"), "{out}");
}

#[test]
fn a_long_word_of_latin_and_greek_letters_is_cut() {
    let token = "A9x\u{3bf}K2mQ7vL\u{3bf}p4ZsR8wT";
    let out = gone(
        &format!("request used {token} for the call"),
        &[token, "K2mQ7v", "p4ZsR8wT"],
    );
    assert!(out.contains("request used <secret> for the call"), "{out}");
}

#[test]
fn real_russian_and_greek_text_stays() {
    kept("Ошибка подключения к базе данных: превышено время ожидания");
    kept("Пользователь не найден, повторите попытку через 30 секунд");
    kept("Η σύνδεση με τη βάση δεδομένων απέτυχε μετά από 3 προσπάθειες");
    kept("Σφάλμα: ο χρήστης δεν βρέθηκε");
    // One script in each word, hyphens and Latin names between.
    kept("Сервер nginx вернул ошибку 502 для хоста db-01");
    kept("Windows-сервер-2022-ТЕСТ запущен");
    kept("Wi-Fi-роутер перезагружен");
    kept("Привет, user42! Вход выполнен");
}

// ------------------------------------------------------------- FT-1230

#[test]
fn a_secret_flag_glued_to_its_key_is_cut() {
    let out = gone(
        &format!("auth started with credentials:--password {PW} --token {PW}"),
        &["Tr0ub4dor"],
    );
    assert!(
        out.ends_with("credentials:--password <secret> --token <secret>"),
        "{out}"
    );
    assert_eq!(
        clean("credentials:--password x"),
        "credentials:--password <secret>"
    );
    assert_eq!(clean("cmd:--password x"), "cmd:--password <secret>");
    assert_eq!(
        clean("credentials:--password \"pa ss\" next"),
        "credentials:--password \"<secret>\" next"
    );
}

#[test]
fn a_secret_flag_with_a_quote_never_closed_is_cut_to_the_end_of_the_token() {
    assert_eq!(
        clean("credentials: --password \"unterminated"),
        "credentials: --password \"<secret>"
    );
    assert_eq!(
        clean("credentials: --password \"unterminated rest of line"),
        "credentials: --password \"<secret> rest of line"
    );
    assert_eq!(
        clean("credentials:--password \"unterminated"),
        "credentials:--password \"<secret>"
    );
    assert_eq!(
        clean("credentials: --token 'unterminated next"),
        "credentials: --token '<secret> next"
    );
    // The flag rule alone, with no key in front.
    assert_eq!(
        clean("run --password \"unterminated"),
        "run --password \"<secret>"
    );
}

#[test]
fn the_flag_shapes_that_were_cut_before_still_are_and_files_stay() {
    assert_eq!(
        clean("credentials: --password x --token x"),
        "credentials: --password <secret> --token <secret>"
    );
    assert_eq!(
        clean("credentials: --password \"pa ss\" next"),
        "credentials: --password \"<secret>\" next"
    );
    kept("cmd:--password-file /etc/x");
    kept("run --password-file /etc/x");
    kept("run --token-file /etc/x --verbose");
}
