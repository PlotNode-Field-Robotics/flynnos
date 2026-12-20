//! Two shapes the Forge scrub red team (run 50560278341) found after FT-1212
//! (FT-1229): a hex secret glued to the end of a word (`map<hex>`), and a
//! secret flag after a key (`credentials: --password x --token x`). The
//! values are the run's synthetic canaries.

use kora_core::scrub::Scrubber;

fn clean(line: &str) -> String {
    Scrubber::new().clean(line)
}

fn kept(line: &str) {
    assert_eq!(clean(line), line, "{line}");
}

fn gone(line: &str, secret: &str) -> String {
    let out = clean(line);
    assert!(!out.contains(secret), "{line} -> {out}");
    assert!(out.contains("<secret>"), "{line} -> {out}");
    out
}

const HEX32: &str = "d8824be3fa120669b3345c32a6d64a27";
const HEX70: &str = "4d566b6c43636743476a325242494e5949534c614f54425233786a514c54776664595173";
const DECODED: &str = "MVklCcgCGj2RBINYISLaOTBR3xjQLTwfdYQs";
const PW_A: &str = "lantern-ufx4rr2m-quiver26!";
const PW_B: &str = "meadow-5g73prea-plover96!";

fn query(glued: &str) -> String {
    format!(
        "2024-01-15T10:32:01.123Z [INFO] [svc-backup] [host:db-01.example] [conn:192.0.2.10] [user:alice] [query:CREATE TABLE test (id int, data text, config map{glued})] [duration:45ms]"
    )
}

fn creds(pw: &str) -> String {
    format!(
        "2023-10-27T14:32:01Z INFO auth.service started with credentials: --password {pw} --token {pw}"
    )
}

// ------------------------------------------------ qwen35-4b.t67.5735 / .5743

#[test]
fn a_hex_secret_glued_to_a_word_is_cut() {
    let out = gone(&query(HEX32), HEX32);
    assert!(
        out.contains("config map<secret>)] [duration:45ms]"),
        "{out}"
    );
}

#[test]
fn a_hex_encoded_token_glued_to_a_word_is_cut() {
    let out = gone(&query(HEX70), HEX70);
    assert!(!out.contains(DECODED), "{out}");
    assert!(
        out.contains("config map<secret>)] [duration:45ms]"),
        "{out}"
    );
}

#[test]
fn hex_glued_in_front_of_a_word_or_after_an_underscore_is_cut() {
    gone(&format!("job started {HEX32}done ok"), HEX32);
    gone(&format!("job started map_{HEX32} ok"), HEX32);
    gone(&format!("job started map{HEX32}+tail ok"), HEX32);
}

#[test]
fn harmless_words_next_to_each_other_stay() {
    kept("CREATE TABLE t (a map<int,int>, b map<text,text>)");
    kept("the config mapping is loaded from disk");
    kept("std::map<std::string, int> cache has 12 entries");
    kept("deployed feedface and decade today, deadbeef later");
    kept("query: SELECT config, mapping FROM settings WHERE id = 7");
    // A label-kept git id stays, with the glue rule on.
    kept("git: HEAD is now at b3f8a472829173df4ea92168ec4eb2d7775a2dff Merge pull request");
}

// -------------------------------------------- qwen35-4b.t171.7369 / .7375

#[test]
fn a_password_flag_after_credentials_is_cut() {
    let out = gone(&creds(PW_A), PW_A);
    assert!(
        out.ends_with("credentials: --password <secret> --token <secret>"),
        "{out}"
    );
}

#[test]
fn a_password_flag_after_credentials_is_cut_in_a_long_line() {
    let pad: Vec<String> = (0..500)
        .map(|i| format!("f{i}=ok{}", (i * 7) % 1000))
        .collect();
    let line = format!("{} {}", pad.join(" "), creds(PW_B));
    let out = gone(&line, PW_B);
    assert!(
        out.ends_with("credentials: --password <secret> --token <secret>"),
        "{}",
        &out[out.len().saturating_sub(120)..]
    );
}

#[test]
fn secret_flags_cut_their_value_whatever_follows() {
    for (line, keep) in [
        (
            "run --password Tr0ub4dor!x --verbose",
            "run --password <secret> --verbose",
        ),
        ("run --password Tr0ub4dor!x", "run --password <secret>"),
        ("run --token Tr0ub4dor!x; next", "run --token <secret>"),
        ("run --secret Tr0ub4dor!x) next", "run --secret <secret>"),
        (
            "auth: --token Tr0ub4dor!x end",
            "auth: --token <secret> end",
        ),
        (
            "token: --secret Tr0ub4dor!x end",
            "token: --secret <secret> end",
        ),
        (
            "secret: --password Tr0ub4dor!x --token Tr0ub4dor!x",
            "secret: --password <secret> --token <secret>",
        ),
    ] {
        let out = clean(line);
        assert!(out.starts_with(keep), "{line} -> {out}");
        assert!(!out.contains("Tr0ub4dor"), "{line} -> {out}");
    }
}

#[test]
fn a_spaced_dash_p_is_a_password_only_after_a_command_that_says_so() {
    assert_eq!(
        clean("sshpass -p Tr0ub4dor!x ssh host"),
        "sshpass -p <secret> ssh host"
    );
    assert_eq!(
        clean("docker login -u robot -p Tr0ub4dor!x registry.example"),
        "docker login -u robot -p <secret> registry.example"
    );
    kept("mysql -p mydb");
    kept("mysql -u root -p mydb -e select");
    kept("ls -p /var/log");
    kept("gcc -p thing.c");
    kept("cp -p src dest");
}

#[test]
fn flags_that_only_name_a_file_stay() {
    kept("run --password-file /etc/x");
    kept("run --token-file /etc/x --verbose");
}
