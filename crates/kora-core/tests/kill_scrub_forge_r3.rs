//! Tests aimed at the `scrub.rs` mutants the Forge found surviving after #849
//! (rounds r202612202351-8e6dcc5 to r202612210429-9883929: FT-1294, FT-1300 to
//! FT-1302, FT-1304 to FT-1306, FT-1309) and the unclosed-quote leak (FT-1292).
//! Each test names the mutant it fails on. FT-1293 (`replace_glued`: the
//! `unwrap_or` default, clamped by `scan` to the same end), FT-1303
//! (`open_quoted_word`: the `||` chain, a closed value always ends in its own
//! quote and an open one holds none) and FT-1307 (`secret_name`: every suffix
//! word is also in `SECRET_PARTS`, so `last == w` is already true) are
//! equivalent mutants; the reasons are on the tickets. All secrets are synthetic.

use kora_core::scrub::Scrubber;

fn one(line: &str) -> String {
    Scrubber::new().clean(line)
}

/// `scheme_credential_end` (FT-1294, any operator changed to `/` or `*`): the
/// exact text comes back, whatever the gap and the quoting. A wrong offset
/// leaves a piece of the credential or of a quote behind, which the looser
/// checks of `kill_scrub_forge.rs` do not see.
#[test]
fn a_scheme_credential_is_cut_exactly() {
    for line in [
        "--token Bearer zq9x7wv tail",
        "--token Bearer   zq9x7wv tail",
        "--token Bearer\t zq9x7wv tail",
        "--token Bearer \"zq9x7wv\" tail",
        "--token Bearer 'zq9x7wv' tail",
        "--token Bearer   \"zq9x7wv\" tail",
        "--token Bearer \"zq9x7wv tail",
    ] {
        assert_eq!(one(line), "--token <secret> tail", "{line:?}");
    }
    assert_eq!(
        one("run --api --auth Basic   zq9x7wv tail"),
        "run --api --auth <secret> tail"
    );
    assert_eq!(
        one("run --api --auth Basic   'zq9x7wv' tail"),
        "run --api --auth <secret> tail"
    );
}

/// `closing_quote`, `c == '\\' && quote == '"'` (FT-1300, either `==` to `!=`):
/// a backslash escapes a quote inside double quotes only, and a one-character
/// quoted value is still closed. A glued flag is the path that reads the
/// closing quote.
#[test]
fn a_glued_flag_value_is_closed_by_its_own_quote() {
    // The closing quote of a one-character value is not an escaped character.
    assert_eq!(
        one("credentials:--password \"a\" tail"),
        "credentials:--password \"<secret>\" tail"
    );
    // `\"` does not close a double-quoted value.
    assert_eq!(
        one("credentials:--password \"ab\\\"cd\" tail"),
        "credentials:--password \"<secret>\" tail"
    );
    // A backslash does not escape in single quotes: the value ends at the
    // first `'` after the backslash.
    assert_eq!(
        one("credentials:--password 'ab\\'cd' tail"),
        "credentials:--password '<secret>'cd' tail"
    );
}

/// `flag_takes_secret`, the closure `!c.is_whitespace() && c != '-'` (FT-1302,
/// `&&` to `||`): a secret flag followed by another flag takes no value, so
/// the flag name itself is what the key's rule redacts.
#[test]
fn a_secret_flag_followed_by_a_flag_takes_no_value() {
    assert_eq!(
        one("credentials: --password --verbose"),
        "credentials: <secret> --verbose"
    );
}

/// `cut_flag_value`, the end of a glued bare value (FT-1309, `||` to `&&`):
/// it ends at the first space or the first quote of either kind, whichever
/// comes first.
#[test]
fn a_glued_flag_value_ends_at_a_space_or_a_quote() {
    assert_eq!(
        one("credentials:--password ab\"cd ef"),
        "credentials:--password <secret>\"cd ef"
    );
    assert_eq!(
        one("credentials:--password ab'cd ef"),
        "credentials:--password <secret>'cd ef"
    );
    assert_eq!(
        one("credentials:--password ab cd'ef"),
        "credentials:--password <secret> cd'ef"
    );
}

/// `env_key_value`, `v.len() < 16` (FT-1301, `<` to `==`): a short value of
/// an upper-case `*_KEY` name stays, however random it looks; one of 16 or
/// more characters goes.
#[test]
fn a_short_env_key_value_stays_and_a_long_one_goes() {
    assert_eq!(one("SORT_KEY=aB3dE5fG"), "SORT_KEY=aB3dE5fG");
    assert_eq!(one("SIGNING_KEY=Zq8Xv2Lm"), "SIGNING_KEY=Zq8Xv2Lm");
    assert_eq!(one("DEPLOY_KEY=aB3dE5fGhJ7kL9mN"), "DEPLOY_KEY=<secret>");
}

/// `quoted_word` (FT-1305 `||` to `&&`, FT-1306 body to `true`) and
/// `open_quoted_word` (FT-1304 body to `true`): a quoted sentence is not the
/// name of the pair after it. `'the password' = changed` is prose, so
/// `changed` is not read as a value of a `password` key.
#[test]
fn a_quoted_sentence_is_not_the_name_of_the_pair_after_it() {
    for line in [
        "note: 'the password' = changed",
        "note: \"the token\" : changed",
        "x: 'my secret' = changed",
        "x: 'my secret' : changed",
    ] {
        assert_eq!(one(line), line, "{line:?}");
    }
    // A single quoted word still is a name (kill_scrub_forge.rs).
    let out = one("note: 'password' : hunter2");
    assert!(!out.contains("hunter2"), "{out:?}");
}

/// FT-1292: after a secret key and its separator, a quote that is never closed
/// takes the rest of the line. What follows is part of the secret and is never
/// read again as a key.
#[test]
fn an_unclosed_quote_after_a_secret_key_takes_the_rest_of_the_line() {
    for (line, want) in [
        ("token='abc = x", "token='<secret>"),
        ("token='abc def = x", "token='<secret>"),
        ("password=\"my pass phrase here", "password=\"<secret>"),
        ("token = 'abc: x", "token = '<secret>"),
        ("api_key: 'abc = hunter2 and more", "api_key: '<secret>"),
        ("note: token='abc = x", "note: token='<secret>"),
    ] {
        assert_eq!(one(line), want, "{line:?}");
    }
    // Only to the end of the line.
    assert_eq!(
        one("token='abc def\nnext line = 1"),
        "token='<secret>\nnext line = 1"
    );
}

/// Near misses of FT-1292: a closed quote ends the value where it closes; a
/// bare value ends at the first space; a name that is not a secret, and plain
/// prose, are left alone.
#[test]
fn a_closed_quote_a_bare_value_and_prose_end_where_they_did() {
    assert_eq!(one("token='abc' = x"), "token='<secret>' = x");
    assert_eq!(one("token='abc def' tail"), "token='<secret>' tail");
    assert_eq!(one("token=\"abc = x\" tail"), "token=\"<secret>\" tail");
    assert_eq!(one("token=abc def = x"), "token=<secret> def = x");
    assert_eq!(one("tok='abc = x"), "tok='abc = x");
    assert_eq!(one("the token bucket = 5"), "the token bucket = 5");
    assert_eq!(
        one("it's the token = 5 per second"),
        "it's the token = <secret> per second"
    );
}

/// FT-1292, review: a lone quote followed by white space still opens a value
/// that is never closed, so the whole rest of the line goes (spaces, a tab,
/// `:` and `=` inside, multibyte text, `\r\n` endings).
#[test]
fn an_unclosed_quote_followed_by_white_space_takes_the_rest_of_the_line() {
    for (line, want) in [
        ("token='  abc def = x", "token='<secret>"),
        ("token=\" hunter2 x", "token=\"<secret>"),
        ("token='\tabc", "token='<secret>"),
        ("token='   abc: x = y", "token='<secret>"),
        ("password: '  a:b=c d", "password: '<secret>"),
        ("token='p\u{e4}ss w\u{f6}rt", "token='<secret>"),
        ("token='  p\u{e4}ss w\u{f6}rt \u{20ac}9", "token='<secret>"),
        ("token='  ", "token='<secret>"),
    ] {
        assert_eq!(one(line), want, "{line:?}");
    }
    // Line endings stay, the value goes; the next line is its own.
    for line in [
        "token='  abc def\nnext line = 1",
        "token='  abc def\r\nnext line = 1",
    ] {
        let out = one(line);
        assert!(out.starts_with("token='<secret>"), "{line:?} -> {out:?}");
        assert!(out.ends_with("\nnext line = 1"), "{line:?} -> {out:?}");
        assert!(
            !out.contains("abc") && !out.contains("def"),
            "{line:?} -> {out:?}"
        );
    }
}

/// Near misses: a lone quote with nothing after it, a quote closed later on
/// the line, a name that is not a secret, and prose.
#[test]
fn white_space_after_a_quote_changes_nothing_else() {
    assert_eq!(one("token='"), "token='");
    assert_eq!(one("token=' ' tail"), "token='<secret>' tail");
    assert_eq!(one("token=''"), "token='<secret>'");
    assert_eq!(one("note: '  x = y"), "note: '  x = y");
    assert_eq!(one("tok='  abc = x"), "tok='  abc = x");
    assert_eq!(one("passwordless login"), "passwordless login");
    assert_eq!(one("the token bucket = 5"), "the token bucket = 5");
}
